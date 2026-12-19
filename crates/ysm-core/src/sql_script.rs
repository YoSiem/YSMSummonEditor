//! Renders a [`CommitRequest`] as an executable SQL Server or MariaDB script.
//!
//! The script mirrors what a direct database save does, statement for
//! statement, and runs as a single transaction. IDs of cloned trees and stat
//! rows are allocated by the script itself at execution time.

mod creation;
pub use creation::{string_inserts, summon_inserts};

use std::fmt::Write;

use crate::commit::{
    CommitRequest, SkillInsert, StatCommit, TreeCommit, is_sql_identifier, is_updatable_skill_column, tree_slot_column,
};
use crate::model::{SkillTreeEntry, Stat};
use crate::random_group::RandomSkillGroup;
use crate::value::FieldValue;

/// Empty trees reserve their ID through a summon slot even without any skill rows.
pub const SQL_SERVER_NEXT_TREE_ID: &str = "SELECT ISNULL(MAX(tree_id), 0) + 1 FROM (
    SELECT MAX(skill_tree_id) AS tree_id FROM SkillTreeResource WITH (UPDLOCK, HOLDLOCK)
    UNION ALL SELECT MAX(slots.tree_id) FROM SummonResource s WITH (UPDLOCK, HOLDLOCK)
    CROSS APPLY (VALUES (s.skill_tree1_id), (s.skill_tree2_id), (s.skill_tree3_id),
                        (s.skill_tree4_id), (s.skill_tree5_id)) slots(tree_id)
) used";

const TREE_COLUMNS: &str = "skill_tree_id, skill_id, skill_group_id, min_skill_lv, max_skill_lv, lv, job_lv, \
     need_skill_id_1, need_skill_lv_1, need_skill_id_2, need_skill_lv_2, need_skill_id_3, need_skill_lv_3, \
     cenhance_min, cenhance_max";

/// The CLI delimiter directives are only needed for export. The application
/// sends the same compound statement directly over the database connection.
pub fn render_mariadb_script(request: &CommitRequest, generated_at: &str) -> String {
    format!(
        "-- YSM Summon Editor change script for MariaDB\n\
         -- Generated: {generated_at}\n\
         -- Run as a standalone transaction in the target database.\n\
         DELIMITER //\n{}//\nDELIMITER ;\n",
        mariadb_batch(request)
    )
}

pub fn mariadb_batch(request: &CommitRequest) -> String {
    mariadb_write_block(request, true)
}

/// The caller may already hold a serializable transaction while rechecking the review.
pub fn mariadb_write_block(request: &CommitRequest, own_transaction: bool) -> String {
    let mut sql = String::from(
        "BEGIN NOT ATOMIC\n\
         DECLARE new_tree_id INT;\n\
         DECLARE new_stat_id INT;\n",
    );
    if own_transaction {
        sql.push_str("DECLARE EXIT HANDLER FOR SQLEXCEPTION BEGIN ROLLBACK; RESIGNAL; END;\nSET TRANSACTION ISOLATION LEVEL SERIALIZABLE;\nSTART TRANSACTION;\n");
    }
    sql.push_str(&string_inserts(&request.string_inserts, true));
    for insert in &request.skill_inserts {
        write_skill_insert(&mut sql, insert, true);
    }
    sql.push_str(&summon_inserts(&request.summon_inserts, true));
    for tree in &request.trees {
        let target = if tree.clone_if_shared {
            let Some(column) = tree_slot_column(tree.slot) else {
                let _ = writeln!(sql, "SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'Invalid skill tree slot';");
                continue;
            };
            // Empty trees are also reserved by their references in SummonResource.
            let _ = writeln!(
                sql,
                "SET new_tree_id = 1 + GREATEST(
                    COALESCE((SELECT MAX(skill_tree_id) FROM SkillTreeResource), 0),
                    COALESCE((SELECT MAX(GREATEST(skill_tree1_id, skill_tree2_id, skill_tree3_id, skill_tree4_id, skill_tree5_id)) FROM SummonResource), 0)
                );
                UPDATE SummonResource SET {column} = new_tree_id WHERE id = {} AND {column} = {};
                IF ROW_COUNT() <> 1 THEN
                    SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'The summon skill tree changed. Reload before saving.';
                END IF;",
                tree.summon_id, tree.original_tree_id
            );
            "new_tree_id".to_owned()
        } else {
            let _ = writeln!(sql, "DELETE FROM SkillTreeResource WHERE skill_tree_id = {};", tree.original_tree_id);
            tree.original_tree_id.to_string()
        };
        for entry in &tree.entries {
            let _ = writeln!(
                sql,
                "INSERT INTO SkillTreeResource ({TREE_COLUMNS}, jp_ratio) VALUES ({target}, {}, {});",
                entry_values(entry),
                entry.jp_ratio
            );
        }
    }

    let stat_columns = Stat::ALL.map(|stat| format!("`{}`", stat.column()));
    let columns = stat_columns.join(", ");
    for stat in request.stats.iter().filter(|stat| stat.original_stat_id > 0 && stat.summon_id > 0) {
        if stat.clone_if_shared {
            let values = stat.stats.values.map(|value| value.to_string()).join(", ");
            let _ = writeln!(
                sql,
                "SET new_stat_id = 1 + GREATEST(
                    COALESCE((SELECT MAX(id) FROM StatResource), 0),
                    COALESCE((SELECT MAX(stat_id) FROM SummonResource), 0)
                );
                INSERT INTO StatResource (id, {columns}) VALUES (new_stat_id, {values});
                UPDATE SummonResource SET stat_id = new_stat_id WHERE id = {} AND stat_id = {};
                IF ROW_COUNT() <> 1 THEN
                    SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'The summon stat row changed. Reload before saving.';
                END IF;",
                stat.summon_id, stat.original_stat_id
            );
        } else {
            let assignments = assignments(&stat_columns, &stat.stats.values);
            let _ = writeln!(sql, "UPDATE StatResource SET {assignments} WHERE id = {};", stat.original_stat_id);
        }
    }
    for bonus in request.level_bonuses.iter().filter(|bonus| bonus.bonus_id > 0) {
        let id = bonus.bonus_id;
        let assignments = assignments(&stat_columns, &bonus.values);
        let values = bonus.values.map(|value| value.to_string()).join(", ");
        // This resource has no unique key on id in the Arcadia schema.
        let _ = writeln!(
            sql,
            "IF EXISTS (SELECT 1 FROM CreatureLevelBonus WHERE id = {id}) THEN
                UPDATE CreatureLevelBonus SET {assignments} WHERE id = {id};
            ELSE
                INSERT INTO CreatureLevelBonus (id, {columns}) VALUES ({id}, {values});
            END IF;"
        );
    }
    for group in request.random_groups.iter().filter(|group| group.group_id > 0) {
        let slots = group.slots();
        let columns: Vec<_> = (1..=slots.len()).map(|index| format!("skill_id_{index}")).collect();
        let assignments = assignments(&columns, &slots);
        let columns = columns.join(", ");
        let values = slots.map(|value| value.to_string()).join(", ");
        let id = group.group_id;
        let use_code = group.use_code();
        let _ = write!(
            sql,
            "INSERT INTO SummonRandomSkillResource (sid, use_code, {columns}) VALUES ({id}, {use_code}, {values})"
        );
        if !group.insert_only() {
            let _ = write!(sql, " ON DUPLICATE KEY UPDATE use_code = {use_code}, {assignments}");
        }
        sql.push_str(";\n");
    }
    for skill in &request.skills {
        let assignments: Vec<_> = skill
            .changes
            .iter()
            .filter(|change| is_updatable_skill_column(change))
            .map(|change| format!("`{}` = {}", change.name, mariadb_literal(&change.new)))
            .collect();
        if !assignments.is_empty() {
            let _ = writeln!(sql, "UPDATE SkillResource SET {} WHERE id = {};", assignments.join(", "), skill.skill_id);
        }
    }
    if own_transaction {
        sql.push_str("COMMIT;\n");
    }
    sql.push_str("END");
    sql
}

fn assignments(columns: &[String], values: &[impl std::fmt::Display]) -> String {
    columns.iter().zip(values).map(|(column, value)| format!("{column} = {value}")).collect::<Vec<_>>().join(", ")
}

fn mariadb_literal(value: &FieldValue) -> String {
    match value {
        FieldValue::Text(text) | FieldValue::Unsupported(text) => {
            // Hex preserves backslashes and Unicode independently of SQL_MODE.
            let mut literal = String::from("CONVERT(X'");
            for byte in text.bytes() {
                let _ = write!(literal, "{byte:02x}");
            }
            literal.push_str("' USING utf8mb4)");
            literal
        }
        value => value.sql_literal(),
    }
}

/// `generated_at` is only printed in the header comment.
pub fn render_script(request: &CommitRequest, generated_at: &str) -> String {
    let mut sql = String::new();
    let w = &mut sql;

    let _ = writeln!(w, "-- YSM Summon Editor change script");
    let _ = writeln!(w, "-- Generated: {generated_at}");
    let _ = writeln!(w, "-- Runs as one transaction; any error rolls everything back.");
    let _ = writeln!(w);
    let _ = writeln!(w, "SET XACT_ABORT ON;");
    let _ = writeln!(w, "BEGIN TRANSACTION;");
    w.push_str(&string_inserts(&request.string_inserts, false));

    for insert in &request.skill_inserts {
        let _ = writeln!(w);
        write_skill_insert(w, insert, false);
    }
    w.push_str(&summon_inserts(&request.summon_inserts, false));
    let mut clone_index = 0;
    for tree in &request.trees {
        let _ = writeln!(w);
        write_tree(w, tree, &mut clone_index);
    }

    let mut stat_clone_index = 0;
    for stat in request.stats.iter().filter(|s| s.original_stat_id > 0 && s.summon_id > 0) {
        let _ = writeln!(w);
        write_stat(w, stat, &mut stat_clone_index);
    }

    for bonus in request.level_bonuses.iter().filter(|b| b.bonus_id > 0) {
        let _ = writeln!(w);
        let _ = writeln!(w, "-- Growth bonus {}", bonus.bonus_id);
        let assignments = Stat::ALL.map(|s| format!("[{}] = {}", s.column(), bonus.values[s.index()])).join(", ");
        let columns = Stat::ALL.map(|s| format!("[{}]", s.column())).join(", ");
        let values = Stat::ALL.map(|s| bonus.values[s.index()].to_string()).join(", ");
        let id = bonus.bonus_id;
        let _ = writeln!(w, "IF EXISTS (SELECT 1 FROM [CreatureLevelBonus] WHERE [id] = {id})");
        let _ = writeln!(w, "    UPDATE [CreatureLevelBonus] SET {assignments} WHERE [id] = {id};");
        let _ = writeln!(w, "ELSE");
        let _ = writeln!(w, "    INSERT INTO [CreatureLevelBonus] ([id], {columns}) VALUES ({id}, {values});");
    }

    for group in request.random_groups.iter().filter(|g| g.group_id > 0) {
        let _ = writeln!(w);
        write_random_group(w, group);
    }

    for skill in &request.skills {
        let assignments: Vec<String> = skill
            .changes
            .iter()
            .filter(|c| is_sql_identifier(&c.name) && !c.name.eq_ignore_ascii_case("id"))
            .map(|c| format!("[{}] = {}", c.name, c.new.sql_literal()))
            .collect();
        if assignments.is_empty() {
            continue;
        }
        let _ = writeln!(w);
        let _ = writeln!(w, "-- Skill {}", skill.skill_id);
        let _ = writeln!(w, "UPDATE SkillResource SET {} WHERE id = {};", assignments.join(", "), skill.skill_id);
    }

    let _ = writeln!(w);
    let _ = writeln!(w, "COMMIT TRANSACTION;");
    sql
}

/// SQL Server runs the same insert in a driver-managed transaction.
pub fn sql_server_skill_insert(insert: &SkillInsert) -> String {
    let mut sql = String::new();
    write_skill_insert(&mut sql, insert, false);
    sql
}

fn write_skill_insert(sql: &mut String, insert: &SkillInsert, mariadb: bool) {
    let raise = |sql: &mut String, message: &str| {
        if mariadb {
            let _ = writeln!(sql, "SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = '{message}';");
        } else {
            let _ = writeln!(sql, "THROW 50001, N'{message}', 1;");
        }
    };
    if insert.validate().is_err() {
        raise(sql, "The new skill ID or skill columns are invalid.");
        return;
    }

    let id = insert.skill_id;
    let source = insert.record.skill_id;
    let quote = |column: &str| if mariadb { format!("`{column}`") } else { format!("[{column}]") };
    let id_column = quote("id");
    let table = quote("SkillResource");
    let lock = if mariadb { "" } else { " WITH (UPDLOCK, HOLDLOCK)" };
    let then = if mariadb { " THEN" } else { "" };
    let _ = writeln!(sql, "-- New skill {id}, using skill {source} as the template");
    let _ = writeln!(sql, "IF EXISTS (SELECT 1 FROM {table}{lock} WHERE {id_column} = {id}){then}");
    raise(sql, &format!("Skill {id} already exists. Choose a different ID."));
    if mariadb {
        let _ = writeln!(sql, "END IF;");
    }

    let mut columns = vec![id_column.clone()];
    let mut values = vec![id.to_string()];
    let mut needs_source = false;
    for field in insert.columns() {
        let quoted = quote(&field.name);
        let value = if !field.kind.is_editable() {
            // Preserve binary, GUID and other types the UI cannot round-trip as typed values.
            needs_source = true;
            format!("src.{quoted}")
        } else {
            match &field.value {
                // A decimal literal cannot represent the full float range in either engine.
                FieldValue::F32(value) => format!("{value:e}"),
                FieldValue::F64(value) => format!("{value:e}"),
                value if mariadb => mariadb_literal(value),
                value => value.sql_literal(),
            }
        };
        columns.push(quoted);
        values.push(value);
    }
    let columns = columns.join(", ");
    let values = values.join(", ");
    if needs_source {
        let _ = writeln!(
            sql,
            "INSERT INTO {table} ({columns}) SELECT {values} FROM {table} src WHERE src.{id_column} = {source};"
        );
        let affected = if mariadb { "ROW_COUNT()" } else { "@@ROWCOUNT" };
        let _ = writeln!(sql, "IF {affected} <> 1{then}");
        raise(sql, &format!("Could not copy the read-only columns from skill {source}."));
        if mariadb {
            let _ = writeln!(sql, "END IF;");
        }
    } else {
        let _ = writeln!(sql, "INSERT INTO {table} ({columns}) VALUES ({values});");
    }
}

fn write_tree(w: &mut String, tree: &TreeCommit, clone_index: &mut u32) {
    let target = if tree.clone_if_shared {
        *clone_index += 1;
        let variable = format!("@NewTreeId{clone_index}");
        let _ = writeln!(
            w,
            "-- Summon {} slot {}: clone shared skill tree {} for this summon only",
            tree.summon_id, tree.slot, tree.original_tree_id
        );
        let _ = writeln!(w, "DECLARE {variable} int = ({SQL_SERVER_NEXT_TREE_ID});");
        match tree_slot_column(tree.slot) {
            Some(column) => {
                let _ = writeln!(w, "UPDATE SummonResource SET [{column}] = {variable} WHERE id = {};", tree.summon_id);
            }
            None => {
                let _ = writeln!(w, "-- ERROR: invalid tree slot {}", tree.slot);
            }
        }
        variable
    } else {
        let _ = writeln!(
            w,
            "-- Summon {} slot {}: replace skill tree {}",
            tree.summon_id, tree.slot, tree.original_tree_id
        );
        let _ = writeln!(w, "DELETE FROM SkillTreeResource WHERE skill_tree_id = {};", tree.original_tree_id);
        tree.original_tree_id.to_string()
    };

    for entry in &tree.entries {
        let _ =
            writeln!(w, "INSERT INTO SkillTreeResource ({TREE_COLUMNS}) VALUES ({target}, {});", entry_values(entry));
    }
}

fn entry_values(e: &SkillTreeEntry) -> String {
    format!(
        "{}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}",
        e.skill_id,
        e.skill_group_id,
        e.min_skill_lv,
        e.max_skill_lv,
        e.lv,
        e.job_lv,
        e.need_skill_id[0],
        e.need_skill_lv[0],
        e.need_skill_id[1],
        e.need_skill_lv[1],
        e.need_skill_id[2],
        e.need_skill_lv[2],
        e.cenhance_min,
        e.cenhance_max
    )
}

fn write_stat(w: &mut String, stat: &StatCommit, clone_index: &mut u32) {
    let columns = Stat::ALL.map(|s| format!("[{}]", s.column())).join(", ");
    let values = Stat::ALL.map(|s| stat.stats.get(s).to_string()).join(", ");

    if stat.clone_if_shared {
        *clone_index += 1;
        let variable = format!("@NewStatId{clone_index}");
        let _ = writeln!(
            w,
            "-- Summon {}: clone shared stat row {} for this summon only",
            stat.summon_id, stat.original_stat_id
        );
        let _ = writeln!(
            w,
            "DECLARE {variable} int = (SELECT ISNULL(MAX([id]), 0) + 1 FROM [StatResource] WITH (UPDLOCK, HOLDLOCK));"
        );
        let _ = writeln!(w, "INSERT INTO [StatResource] ([id], {columns}) VALUES ({variable}, {values});");
        let _ = writeln!(w, "UPDATE [SummonResource] SET [stat_id] = {variable} WHERE [id] = {};", stat.summon_id);
    } else {
        let assignments = Stat::ALL.map(|s| format!("[{}] = {}", s.column(), stat.stats.get(s))).join(", ");
        let _ = writeln!(w, "-- Stat row {}", stat.original_stat_id);
        let _ = writeln!(w, "UPDATE [StatResource] SET {assignments} WHERE [id] = {};", stat.original_stat_id);
    }
}

fn write_random_group(w: &mut String, group: &RandomSkillGroup) {
    let id = group.group_id;
    let slots = group.slots();
    let assignments: Vec<String> =
        slots.iter().enumerate().map(|(i, skill)| format!("[skill_id_{}] = {skill}", i + 1)).collect();
    let columns: Vec<String> = (1..=slots.len()).map(|i| format!("[skill_id_{i}]")).collect();
    let values: Vec<String> = slots.iter().map(i32::to_string).collect();

    let _ = writeln!(w, "-- Random skill group {id}");
    if !group.insert_only() {
        let _ = writeln!(w, "IF EXISTS (SELECT 1 FROM [SummonRandomSkillResource] WHERE [sid] = {id})");
        let _ = writeln!(
            w,
            "    UPDATE [SummonRandomSkillResource] SET [use_code] = {}, {} WHERE [sid] = {id};",
            group.use_code(),
            assignments.join(", ")
        );
        let _ = writeln!(w, "ELSE");
    }
    let _ = writeln!(
        w,
        "    INSERT INTO [SummonRandomSkillResource] ([sid], [use_code], {}) VALUES ({id}, {}, {});",
        columns.join(", "),
        group.use_code(),
        values.join(", ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commit::{FieldChange, LevelBonusUpsert, SkillUpdate};
    use crate::model::StatBlock;
    use crate::value::{FieldKind, FieldValue};
    use rust_decimal::Decimal;

    fn tree(clone: bool, entries: Vec<SkillTreeEntry>) -> TreeCommit {
        TreeCommit { summon_id: 3, slot: 2, original_tree_id: 30, entries, clone_if_shared: clone }
    }

    #[test]
    fn script_is_wrapped_in_a_transaction() {
        let sql = render_script(&CommitRequest::default(), "2026-11-17 10:00:00");
        assert!(sql.contains("-- Generated: 2026-11-17 10:00:00"));
        assert!(sql.contains("SET XACT_ABORT ON;\nBEGIN TRANSACTION;"));
        assert!(sql.trim_end().ends_with("COMMIT TRANSACTION;"));
    }

    #[test]
    fn in_place_tree_is_deleted_and_reinserted() {
        let mut entry = SkillTreeEntry::new_row(30, 5);
        entry.skill_id = 400;
        entry.need_skill_id[1] = 9;
        let request = CommitRequest { trees: vec![tree(false, vec![entry])], ..Default::default() };
        let sql = render_script(&request, "now");

        assert!(sql.contains("DELETE FROM SkillTreeResource WHERE skill_tree_id = 30;"));
        assert!(sql.contains("VALUES (30, 400, 0, 1, 1, 5, 1, 0, 0, 9, 0, 0, 0, 0, 0);"));
        assert!(!sql.contains("DECLARE"));
    }

    #[test]
    fn cloned_tree_allocates_an_id_and_repoints_the_summon_slot() {
        let entry = SkillTreeEntry::new_row(30, 1);
        let request = CommitRequest { trees: vec![tree(true, vec![entry]), tree(true, vec![])], ..Default::default() };
        let sql = render_script(&request, "now");

        assert!(sql.contains(&format!("DECLARE @NewTreeId1 int = ({SQL_SERVER_NEXT_TREE_ID});")));
        assert!(sql.contains("UPDATE SummonResource SET [skill_tree2_id] = @NewTreeId1 WHERE id = 3;"));
        assert!(sql.contains("VALUES (@NewTreeId1, 0, 0, 1, 1, 1, 1,"));
        assert!(sql.contains(&format!("DECLARE @NewTreeId2 int = ({SQL_SERVER_NEXT_TREE_ID});")));
        assert!(!sql.contains("DELETE FROM SkillTreeResource"));
    }

    #[test]
    fn stats_bonuses_and_groups_are_executable_statements() {
        let request = CommitRequest {
            stats: vec![
                StatCommit {
                    summon_id: 3,
                    original_stat_id: 90,
                    stats: StatBlock { id: 90, values: [1, 2, 3, 4, 5, 6, 7] },
                    clone_if_shared: false,
                },
                StatCommit {
                    summon_id: 4,
                    original_stat_id: 91,
                    stats: StatBlock { id: 91, values: [9; 7] },
                    clone_if_shared: true,
                },
            ],
            level_bonuses: vec![LevelBonusUpsert { bonus_id: 12, values: [Decimal::new(15, 1); 7] }],
            random_groups: vec![RandomSkillGroup::new(7, [20, 10])],
            ..Default::default()
        };
        let sql = render_script(&request, "now");

        assert!(sql.contains(
            "UPDATE [StatResource] SET [str] = 1, [vit] = 2, [dex] = 3, [agi] = 4, [int] = 5, [men] = 6, [luk] = 7 WHERE [id] = 90;"
        ));
        assert!(sql.contains("DECLARE @NewStatId1 int"));
        assert!(sql.contains("UPDATE [SummonResource] SET [stat_id] = @NewStatId1 WHERE [id] = 4;"));
        assert!(sql.contains("IF EXISTS (SELECT 1 FROM [CreatureLevelBonus] WHERE [id] = 12)"));
        assert!(sql.contains("    UPDATE [CreatureLevelBonus] SET [str] = 1.5,"));
        assert!(sql.contains("IF EXISTS (SELECT 1 FROM [SummonRandomSkillResource] WHERE [sid] = 7)"));
        assert!(sql.contains("SET [use_code] = 2, [skill_id_1] = 10, [skill_id_2] = 20, [skill_id_3] = 0,"));
        assert!(sql.lines().all(|line| !line.trim_start().starts_with("-- IF EXISTS")), "nothing is commented out");
    }

    #[test]
    fn skill_updates_use_typed_literals_and_skip_unsafe_columns() {
        let change = |name: &str, new: FieldValue| FieldChange {
            name: name.into(),
            kind: FieldKind::Text,
            old: FieldValue::Null,
            new,
        };
        let request = CommitRequest {
            skills: vec![SkillUpdate {
                skill_id: 55,
                changes: vec![
                    change("var1", FieldValue::F64(1.5)),
                    change("note", FieldValue::Text("it's".into())),
                    change("id", FieldValue::I32(1)),
                    change("x]; DROP TABLE y;--", FieldValue::I32(1)),
                ],
            }],
            ..Default::default()
        };
        let sql = render_script(&request, "now");

        assert!(sql.contains("UPDATE SkillResource SET [var1] = 1.5, [note] = N'it''s' WHERE id = 55;"));
        assert!(!sql.contains("DROP TABLE"));
    }
}
