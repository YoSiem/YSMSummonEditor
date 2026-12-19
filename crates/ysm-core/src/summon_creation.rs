//! Template-backed, standalone summons. Database-sourced column lists preserve engine-specific model and card data.
use crate::commit::CommitRequest;
use crate::model::{SkillTreeEntry, SummonListItem, TREE_SLOTS};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SummonSpec {
    pub template_id: i32,
    pub summon_id: i32,
    pub name: String,
    #[serde(default = "copy_by_default")]
    pub copy_skills: bool,
    #[serde(default)]
    pub skills: Vec<SummonSkill>,
}

fn copy_by_default() -> bool {
    true
}
fn slot_one() -> u8 {
    1
}
fn level_one() -> i32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SummonSkill {
    pub skill_id: i32,
    #[serde(default = "slot_one")]
    pub slot: u8,
    #[serde(default = "level_one")]
    pub level: i32,
    #[serde(default = "level_one")]
    pub job_lv: i32,
    #[serde(default = "level_one")]
    pub min_skill_lv: i32,
    #[serde(default = "level_one")]
    pub max_skill_lv: i32,
}

impl SummonSkill {
    pub fn entry(&self, tree_id: i32) -> SkillTreeEntry {
        SkillTreeEntry {
            skill_id: self.skill_id,
            job_lv: self.job_lv,
            min_skill_lv: self.min_skill_lv,
            max_skill_lv: self.max_skill_lv,
            ..SkillTreeEntry::new_row(tree_id, self.level)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummonColumns {
    pub summon: Vec<String>,
    pub card: Vec<String>,
    pub tree: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummonCreationContext {
    pub template: SummonListItem,
    pub columns: SummonColumns,
    pub next_summon_id: i32,
    pub next_card_id: i32,
    pub next_stat_id: i32,
    pub next_tree_id: i32,
    pub next_string_code: i32,
}

impl SummonCreationContext {
    pub fn context_json(&self) -> serde_json::Value {
        serde_json::json!({
            "template_id": self.template.summon_id, "name": self.template.summon_name,
            "suggested_summon_id": self.next_summon_id, "tree_ids": self.template.skill_tree_ids,
            "card_id": self.template.card_id, "stat_id": self.template.stat_id,
            "result": "Independent single-form summon and card using the template appearance and stats. copy_skills controls inherited tree rows. skills adds new rows."
        })
    }

    pub fn prepare(&self, spec: &SummonSpec, staged: &CommitRequest) -> Result<SummonInsert, String> {
        if spec.summon_id < self.next_summon_id {
            return Err(format!("Choose a summon ID starting at {} for this proposal.", self.next_summon_id));
        }
        if staged.summon_inserts.iter().any(|s| s.spec.summon_id == spec.summon_id) {
            return Err(format!("Summon {} is already staged.", spec.summon_id));
        }
        let previous = &staged.summon_inserts;
        let first_tree_id = free_id(self.next_tree_id, previous.iter().flat_map(|s| s.tree_ids))?;
        let mut assigned = 0;
        let mut tree_ids = [0; TREE_SLOTS];
        for (idx, target) in tree_ids.iter_mut().enumerate() {
            if idx == 0
                || (spec.copy_skills && self.template.skill_tree_ids[idx] > 0)
                || spec.skills.iter().any(|s| usize::from(s.slot) == idx + 1)
            {
                *target = first_tree_id.checked_add(assigned).ok_or("Tree ID range exhausted.")?;
                assigned += 1;
            }
        }
        let insert = SummonInsert {
            spec: spec.clone(),
            source: self.template.clone(),
            columns: self.columns.clone(),
            tree_ids,
            card_id: if self.template.card_id > 0 {
                free_id(self.next_card_id, previous.iter().map(|s| s.card_id))?
            } else {
                0
            },
            stat_id: if self.template.stat_id > 0 {
                free_id(self.next_stat_id, previous.iter().map(|s| s.stat_id))?
            } else {
                0
            },
            name_code: free_id(self.next_string_code, staged.string_inserts.iter().map(|s| s.code))?,
        };
        insert.validate()?;
        Ok(insert)
    }
}

fn free_id(first: i32, used: impl IntoIterator<Item = i32>) -> Result<i32, String> {
    let max = used.into_iter().max().unwrap_or(0);
    max.checked_add(1).map(|id| first.max(id)).ok_or_else(|| "Resource ID range exhausted.".into())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummonInsert {
    pub spec: SummonSpec,
    pub source: SummonListItem,
    pub columns: SummonColumns,
    pub card_id: i32,
    pub stat_id: i32,
    pub name_code: i32,
    pub tree_ids: [i32; TREE_SLOTS],
}

impl SummonInsert {
    pub fn validate(&self) -> Result<(), String> {
        let s = &self.spec;
        if s.template_id <= 0
            || s.template_id != self.source.summon_id
            || s.summon_id <= 0
            || s.summon_id == s.template_id
        {
            return Err("Choose a new positive summon ID and a loaded template.".into());
        }
        if s.name.trim().is_empty() || s.name.chars().count() > 128 || s.name.chars().any(char::is_control) {
            return Err("Enter a summon name of 1–128 printable characters.".into());
        }
        if self.name_code <= 0
            || ((self.card_id > 0) != (self.source.card_id > 0))
            || ((self.stat_id > 0) != (self.source.stat_id > 0))
        {
            return Err("Invalid new summon resource IDs.".into());
        }
        let mut added = std::collections::HashSet::new();
        for skill in &s.skills {
            // The game server exposes 50 ranks in SkillBase::MAX_SKILL_LEVEL.
            if !(1..=50).contains(&skill.min_skill_lv) || !(skill.min_skill_lv..=50).contains(&skill.max_skill_lv) {
                return Err(format!(
                    "Skill #{} needs skill ranks from 1 to 50 with minimum ≤ maximum.",
                    skill.skill_id
                ));
            }
            if !(0..=255).contains(&skill.job_lv) {
                return Err(format!("Skill #{} needs a job level from 0 to 255.", skill.skill_id));
            }
            if skill.skill_id <= 0
                || !(1..=5).contains(&skill.slot)
                || !(0..=255).contains(&skill.level)
                || self.tree_ids[usize::from(skill.slot) - 1] <= 0
                || !added.insert((skill.slot, skill.skill_id, skill.level))
            {
                return Err("Each added skill needs a valid ID, slot (1–5), level (0–255), and distinct row.".into());
            }
        }
        let mut trees = std::collections::HashSet::new();
        for id in self.tree_ids.into_iter().filter(|id| *id != 0) {
            if id < 0 || self.source.skill_tree_ids.contains(&id) || !trees.insert(id) {
                return Err("Invalid new tree ID.".into());
            }
        }
        for (table, cols, required) in [
            (
                "SummonResource",
                &self.columns.summon,
                &[
                    "id",
                    "name_id",
                    "form",
                    "evolve_target",
                    "card_id",
                    "stat_id",
                    "skill_tree1_id",
                    "skill_tree2_id",
                    "skill_tree3_id",
                    "skill_tree4_id",
                    "skill_tree5_id",
                ][..],
            ),
            (
                "ItemResource",
                &self.columns.card,
                if self.card_id > 0 { &["id", "name_id", "summon_id"][..] } else { &[] },
            ),
            ("SkillTreeResource", &self.columns.tree, &["skill_tree_id", "skill_id"][..]),
        ] {
            let mut names = std::collections::HashSet::new();
            for column in cols {
                // Rappelz card schemas contain the quoted identifier `2nd_array`.
                let quotable = !column.is_empty() && column.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
                if !quotable || !names.insert(column.to_ascii_lowercase()) {
                    return Err(format!("Cannot copy {table} column {column:?}."));
                }
            }
            if let Some(missing) = required.iter().find(|c| !names.contains(**c)) {
                return Err(format!("The {table} template is missing writable column {missing}."));
            }
        }
        Ok(())
    }
}
