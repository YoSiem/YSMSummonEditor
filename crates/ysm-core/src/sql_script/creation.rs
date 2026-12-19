use std::fmt::Write;

use crate::commit::{StringInsert, tree_slot_column};
use crate::model::Stat;
use crate::summon_creation::SummonInsert;
use crate::value::FieldValue;

use super::{TREE_COLUMNS, entry_values, mariadb_literal};

struct Sql {
    maria: bool,
    sql: String,
}

impl Sql {
    fn new(maria: bool) -> Self {
        Self { maria, sql: String::new() }
    }
    fn quote(&self, s: &str) -> String {
        if self.maria { format!("`{s}`") } else { format!("[{s}]") }
    }
    fn lock(&self) -> &'static str {
        if self.maria { "" } else { " WITH (UPDLOCK, HOLDLOCK)" }
    }
    fn guard(&mut self, condition: &str, error: &str) {
        if self.maria {
            let _ =
                writeln!(self.sql, "IF {condition} THEN SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = '{error}'; END IF;");
        } else {
            let _ = writeln!(self.sql, "IF {condition} THROW 50001, N'{error}', 1;");
        }
    }
    fn exists(&mut self, table: &str, filter: &str, expected: bool, error: &str) {
        let neg = if expected { "NOT " } else { "" };
        self.guard(&format!("{neg}EXISTS (SELECT 1 FROM {table}{} WHERE {filter})", self.lock()), error);
    }
    fn copy(&mut self, table: &str, columns: &[String], overrides: &[(&str, i32)], filter: &str) {
        let names: Vec<_> = columns.iter().map(|col| self.quote(col)).collect();
        let values: Vec<_> = columns
            .iter()
            .zip(&names)
            .map(|(col, name)| {
                overrides
                    .iter()
                    .find(|(field, _)| col.eq_ignore_ascii_case(field))
                    .map_or_else(|| format!("src.{name}"), |(_, v)| v.to_string())
            })
            .collect();
        let _ = writeln!(
            self.sql,
            "INSERT INTO {table} ({}) SELECT {} FROM {table} src{} WHERE {filter};",
            names.join(", "),
            values.join(", "),
            self.lock()
        );
    }
}

pub fn string_inserts(inserts: &[StringInsert], maria: bool) -> String {
    let mut writer = Sql::new(maria);
    for text in inserts {
        if text.validate().is_err() {
            writer.guard("1=1", "Invalid text code or value.");
            continue;
        }
        let code = text.code;
        writer.exists(
            "StringResource",
            &format!("code = {code}"),
            false,
            "Text code already exists. Refresh the proposal.",
        );
        let value = FieldValue::Text(text.value.clone());
        let value = if maria {
            mariadb_literal(&value)
        } else {
            // sqlcmd processes GO and variable directives even in multi-line script input.
            let mut encoded = String::from("CONVERT(nvarchar(max), 0x");
            for byte in text.value.encode_utf16().flat_map(u16::to_le_bytes) {
                let _ = write!(encoded, "{byte:02X}");
            }
            encoded.push(')');
            encoded
        };
        let columns = ["name", "group_id", "code", "value"].map(|c| writer.quote(c)).join(", ");
        let _ =
            writeln!(writer.sql, "INSERT INTO StringResource ({columns}) VALUES ('YSM_{code}', 0, {code}, {value});");
    }
    writer.sql
}

pub fn summon_inserts(inserts: &[SummonInsert], maria: bool) -> String {
    let mut writer = Sql::new(maria);
    for insert in inserts {
        if insert.validate().is_err() {
            writer.guard("1=1", "Invalid new summon or template schema.");
            continue;
        }
        let source = &insert.source;
        let spec = &insert.spec;
        let target = spec.summon_id;
        let _ = writeln!(writer.sql, "-- Standalone summon {target} from template {}", source.summon_id);
        let mut source_filter =
            format!("id = {} AND stat_id = {} AND card_id = {}", source.summon_id, source.stat_id, source.card_id);
        for (idx, old) in source.skill_tree_ids.iter().enumerate() {
            let _ = write!(source_filter, " AND skill_tree{}_id = {old}", idx + 1);
        }
        writer.exists("SummonResource", &source_filter, true, "Summon template changed. Refresh the proposal.");
        writer.exists("StringResource", &format!("code = {}", insert.name_code), true, "Missing new summon name.");
        writer.exists("SummonResource",&format!("id = {target} OR evolve_target = {target} OR (form >= 2 AND id - 1 = {target}) OR (form >= 3 AND id - 2 = {target})"),false,"Summon ID already in use.");
        writer.exists("CreatureLevelBonus", &format!("id = {target}"), false, "Growth bonus ID already in use.");
        if insert.card_id > 0 {
            writer.exists(
                "ItemResource",
                &format!("id = {}", source.card_id),
                true,
                "Summon template card is missing.",
            );
            writer.exists("ItemResource", &format!("id = {}", insert.card_id), false, "Card ID already in use.");
            writer.exists(
                "SummonResource",
                &format!("card_id = {}", insert.card_id),
                false,
                "Card ID already referenced.",
            );
        }
        let stat_cols: Vec<_> =
            std::iter::once("id".to_owned()).chain(Stat::ALL.map(|s| s.column().to_owned())).collect();
        if insert.stat_id > 0 {
            writer.guard(
                &format!("(SELECT COUNT(*) FROM StatResource{} WHERE id = {}) <> 1", writer.lock(), source.stat_id),
                "Template must have exactly one base stat row.",
            );
            writer.exists("StatResource", &format!("id = {}", insert.stat_id), false, "Stat ID already in use.");
            writer.exists(
                "SummonResource",
                &format!("stat_id = {}", insert.stat_id),
                false,
                "Stat ID already referenced.",
            );
            writer.copy("StatResource", &stat_cols, &[("id", insert.stat_id)], &format!("src.id = {}", source.stat_id));
        }
        writer.guard(
            &format!("(SELECT COUNT(*) FROM CreatureLevelBonus{} WHERE id = {}) > 1", writer.lock(), source.summon_id),
            "Template has duplicate growth rows.",
        );
        writer.copy("CreatureLevelBonus", &stat_cols, &[("id", target)], &format!("src.id = {}", source.summon_id));
        let mut overrides = vec![
            ("id", target),
            ("card_id", insert.card_id),
            ("stat_id", insert.stat_id),
            ("name_id", insert.name_code),
            ("evolve_target", 0),
            ("form", 1),
        ];
        for (idx, tid) in insert.tree_ids.iter().copied().enumerate() {
            let slot = (idx + 1) as u8;
            let Some(column) = tree_slot_column(slot) else { continue };
            overrides.push((column, tid));
            if tid == 0 {
                continue;
            }
            writer.exists(
                "SkillTreeResource",
                &format!("skill_tree_id = {tid}"),
                false,
                "Skill tree ID already in use.",
            );
            let filters = (1..=5).map(|i| format!("skill_tree{i}_id = {tid}")).collect::<Vec<_>>().join(" OR ");
            writer.exists("SummonResource", &filters, false, "Skill tree ID already referenced.");
            let from = source.skill_tree_ids[idx];
            if spec.copy_skills && from > 0 {
                writer.copy(
                    "SkillTreeResource",
                    &insert.columns.tree,
                    &[("skill_tree_id", tid)],
                    &format!("src.skill_tree_id = {from}"),
                );
            }
            for skill in spec.skills.iter().filter(|s| s.slot == slot) {
                writer.exists("SkillResource", &format!("id = {}", skill.skill_id), true, "An added skill is missing.");
                writer.exists(
                    "SkillTreeResource",
                    &format!("skill_tree_id = {tid} AND skill_id = {} AND lv = {}", skill.skill_id, skill.level),
                    false,
                    "The template already contains the added skill at this level.",
                );
                let row = skill.entry(tid);
                let (jp_col, jp_val) = if insert.columns.tree.iter().any(|c| c.eq_ignore_ascii_case("jp_ratio")) {
                    (", jp_ratio", ", 1")
                } else {
                    ("", "")
                };
                let _ = writeln!(
                    writer.sql,
                    "INSERT INTO SkillTreeResource ({TREE_COLUMNS}{jp_col}) VALUES ({tid}, {}{jp_val});",
                    entry_values(&row)
                );
            }
        }
        if insert.card_id > 0 {
            writer.copy(
                "ItemResource",
                &insert.columns.card,
                &[("id", insert.card_id), ("name_id", insert.name_code), ("summon_id", target)],
                &format!("src.id = {}", source.card_id),
            );
        }
        writer.copy("SummonResource", &insert.columns.summon, &overrides, &format!("src.id = {}", source.summon_id));
    }
    writer.sql
}
