use serde_json::{Value, json};
use std::collections::HashMap;
use ysm_core::commit::{CommitRequest, CommitResult};
use ysm_core::model::{SkillTreeEntry, StatScalingSnapshot};
use ysm_core::value::FieldKind;
use ysm_data::{Result, SummonRepository};

fn same_rows(mut expected: Vec<SkillTreeEntry>, actual: Vec<SkillTreeEntry>, actual_id: i32) -> bool {
    let mut counts = HashMap::<SkillTreeEntry, i64>::new();
    for row in &mut expected {
        row.skill_tree_id = actual_id;
        *counts.entry(*row).or_default() += 1;
    }
    for row in actual {
        *counts.entry(row).or_default() -= 1;
    }
    counts.values().all(|n| *n == 0)
}

#[derive(Default)]
pub(crate) struct Expected {
    chain_ids: Vec<i32>,
    trees: HashMap<i32, Vec<SkillTreeEntry>>,
    scaling: HashMap<i32, StatScalingSnapshot>,
}

impl Expected {
    pub(crate) fn from_stage(s: &crate::Staged) -> Self {
        Self {
            chain_ids: s.inputs.scaling.iter().map(|s| s.summon_id).collect(),
            trees: s
                .session
                .stages()
                .iter()
                .flat_map(|stage| &stage.trees)
                .filter(|t| t.is_editable())
                .map(|t| (t.tree_id, t.original.clone()))
                .collect(),
            scaling: s.inputs.scaling.iter().map(|s| (s.summon_id, s.clone())).collect(),
        }
    }
    fn capture(repo: &mut dyn SummonRepository, r: &CommitRequest, chain_ids: &[i32]) -> Result<Self> {
        let mut expected = Self { chain_ids: chain_ids.to_vec(), ..Default::default() };
        for s in &r.summon_inserts {
            expected.scaling.insert(s.source.summon_id, repo.stat_scaling(s.source.summon_id)?);
            if s.spec.copy_skills {
                for tree in s.source.skill_tree_ids.into_iter().filter(|id| *id > 0) {
                    if let std::collections::hash_map::Entry::Vacant(entry) = expected.trees.entry(tree) {
                        entry.insert(repo.skill_tree_entries(tree)?);
                    }
                }
            }
        }
        Ok(expected)
    }
}

#[derive(Debug, serde::Serialize)]
pub struct ResourceCheck {
    pub kind: String,
    pub id: i32,
    pub matches: bool,
}
#[derive(Debug, Default, serde::Serialize)]
pub struct Readback {
    pub checks: Vec<ResourceCheck>,
    pub read_error: Option<String>,
}
impl Readback {
    pub fn verified(&self) -> bool {
        self.read_error.is_none() && self.checks.iter().all(|c| c.matches)
    }
}
#[derive(Debug, Default)]
pub struct SaveReceipt {
    pub written: CommitResult,
    pub readback: Readback,
}

/// Used by the desktop after the user confirms its final, shared-resource-aware save plan.
pub fn save_and_verify(repo: &mut dyn SummonRepository, req: &CommitRequest, chain_ids: &[i32]) -> Result<SaveReceipt> {
    let expected = Expected::capture(repo, req, chain_ids)?;
    let written = repo.commit(req)?;
    Ok(SaveReceipt { written, readback: verify(repo, req, &expected) })
}

pub(crate) fn verify(repo: &mut dyn SummonRepository, request: &CommitRequest, expected: &Expected) -> Readback {
    let mut report = Readback::default();
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(repo, request, expected, &mut report.checks)));
    report.read_error = match result {
        Ok(Ok(())) if !request.is_empty() && report.checks.is_empty() => {
            Some("No persisted resources were checked.".into())
        }
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some(e.to_string()),
        Err(_) => Some("Database readback stopped unexpectedly.".into()),
    };
    report
}

fn read(
    repo: &mut dyn SummonRepository,
    request: &CommitRequest,
    source: &Expected,
    checks: &mut Vec<ResourceCheck>,
) -> Result<()> {
    let mut checked =
        |kind: &str, id: i32, matches: bool| checks.push(ResourceCheck { kind: kind.to_owned(), id, matches });
    for tree in &request.trees {
        let id = repo
            .summon_by_id(tree.summon_id)?
            .and_then(|s| s.skill_tree_ids.get(usize::from(tree.slot).saturating_sub(1)).copied())
            .unwrap_or(0);
        let matches = id > 0
            && ((id != tree.original_tree_id) == tree.clone_if_shared)
            && same_rows(tree.entries.clone(), repo.skill_tree_entries(id)?, id);
        checked("tree", id, matches);
    }
    for insert in &request.skill_inserts {
        let row = repo.skill_record(insert.skill_id)?;
        checked(
            "skill_insert",
            insert.skill_id,
            insert
                .columns()
                .filter(|f| f.kind != FieldKind::Unsupported)
                .all(|f| row.field(&f.name).is_some_and(|r| r.value == f.value)),
        );
    }
    for skill in &request.skills {
        let row = repo.skill_record(skill.skill_id)?;
        checked(
            "skill_update",
            skill.skill_id,
            skill.changes.iter().all(|f| row.field(&f.name).is_some_and(|r| r.value == f.new)),
        );
    }
    let ids = request.random_groups.iter().map(|g| g.group_id).collect::<Vec<_>>();
    let groups = repo.random_groups(&ids)?;
    for g in &request.random_groups {
        checked("random_group", g.group_id, groups.get(&g.group_id).is_some_and(|db| db.skill_ids() == g.skill_ids()));
    }
    for s in &request.stats {
        let row = repo.stat_scaling(s.summon_id)?;
        checked(
            "base_stats",
            s.summon_id,
            row.base_stats.values == s.stats.values && ((row.stat_id != s.original_stat_id) == s.clone_if_shared),
        );
    }
    if !request.level_bonuses.is_empty() {
        let mut bonuses = HashMap::new();
        for id in &source.chain_ids {
            for row in repo.stat_scaling(*id)?.stage_bonuses {
                if row.exists_in_db {
                    bonuses.insert(row.lookup_id, row.values);
                }
            }
        }
        for b in &request.level_bonuses {
            checked("growth", b.bonus_id, bonuses.get(&b.bonus_id) == Some(&b.values));
        }
    }
    for s in &request.summon_inserts {
        let db = repo.summon_by_id(s.spec.summon_id)?;
        checked(
            "summon",
            s.spec.summon_id,
            db.is_some_and(|r| {
                r.summon_name == s.spec.name
                    && r.card_id == s.card_id
                    && r.stat_id == s.stat_id
                    && r.skill_tree_ids == s.tree_ids
                    && r.evolve_target == 0
                    && r.form == 1
                    && (s.card_id == 0 || r.card_name.as_deref() == Some(s.spec.name.as_str()))
            }),
        );
        for (slot, id) in s.tree_ids.iter().copied().enumerate().filter(|(_, id)| *id > 0) {
            let donor = s.source.skill_tree_ids[slot];
            let mut expected = if s.spec.copy_skills && donor > 0 {
                source
                    .trees
                    .get(&donor)
                    .cloned()
                    .ok_or_else(|| ysm_data::DataError::NotFound(format!("Reviewed donor tree {donor}")))?
            } else {
                Vec::new()
            };
            expected.extend(
                s.spec.skills.iter().filter(|skill| usize::from(skill.slot) == slot + 1).map(|skill| skill.entry(id)),
            );
            checked("summon_tree", id, same_rows(expected, repo.skill_tree_entries(id)?, id));
        }
        if let Some(donor) = source.scaling.get(&s.source.summon_id) {
            let new = repo.stat_scaling(s.spec.summon_id)?;
            if s.stat_id > 0 {
                checked("summon_base_stats", s.stat_id, new.base_stats.values == donor.base_stats.values);
            }
            let own_growth = |s: &ysm_core::model::StatScalingSnapshot| {
                s.stage_bonuses.iter().find(|b| b.lookup_id == s.summon_id && b.exists_in_db).map(|b| b.values)
            };
            checked("summon_growth", s.spec.summon_id, own_growth(&new) == own_growth(donor));
        }
    }
    if !request.string_inserts.is_empty() {
        let codes: Vec<_> = request.string_inserts.iter().map(|s| s.code).collect();
        let values = repo.string_values(&codes)?;
        for string in &request.string_inserts {
            checked("string", string.code, values.get(&string.code) == Some(&string.value));
        }
    }
    Ok(())
}

pub(crate) fn counts(r: CommitResult) -> Value {
    json!({"inserted_summons":r.inserted_summons,"inserted_strings":r.inserted_strings,"updated_trees":r.updated_trees,"inserted_skills":r.inserted_skills,"updated_skills":r.updated_skills,"updated_random_groups":r.updated_random_groups})
}

#[cfg(test)]
mod tests {
    use super::*;
    use ysm_core::commit::StringInsert;
    use ysm_data::InMemoryRepository;

    #[test]
    fn independently_inserted_text_is_read_back_and_a_mismatch_is_reported() {
        let mut repo = InMemoryRepository::new();
        let mut request = CommitRequest {
            string_inserts: vec![StringInsert { code: 71, value: "Żółty".into() }],
            ..Default::default()
        };
        let receipt = save_and_verify(&mut repo, &request, &[]).unwrap();
        assert!(receipt.readback.verified());
        assert_eq!(receipt.readback.checks.len(), 1);
        assert_eq!(receipt.readback.checks[0].kind, "string");
        request.string_inserts[0].value = "Inny".into();
        let mismatched = verify(&mut repo, &request, &Expected::default());
        assert!(!mismatched.verified());
        assert!(!mismatched.checks[0].matches);
        assert!(mismatched.read_error.is_none());
    }
}
