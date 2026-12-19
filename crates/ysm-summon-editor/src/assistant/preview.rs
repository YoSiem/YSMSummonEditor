//! A discussion message owns a materialized preview, independent of the live selection and later edits.
mod skill;
mod ui;

use std::collections::BTreeSet;

use eframe::egui::TextureHandle;
use serde_json::Value;
use ysm_core::assistant::{Inputs, apply};
use ysm_core::commit::CommitRequest;
use ysm_core::model::{EntryField, SkillTreeEntry, Stat};
use ysm_core::session::{EditSession, TreeRef};
use ysm_data::skill_tooltips::{SkillTooltipData, SkillTooltipQuery};

#[derive(Clone, Default)]
pub(super) struct Preview {
    skills: Vec<SkillChange>,
    sections: Vec<Section>,
    generated: Option<(String, TextureHandle)>,
}

#[derive(Clone)]
struct SkillChange {
    id: i32,
    before: Option<SkillCard>,
    after: SkillCard,
    changes: Vec<Change>,
}

#[derive(Clone)]
struct SkillCard {
    name: String,
    icon: Option<String>,
    /// Index zero holds rank one. All markup is rendered off the UI thread.
    ranks: Vec<String>,
    parameters: Vec<(String, String)>,
}

#[derive(Clone)]
struct Section {
    title: String,
    rows: Vec<Change>,
}

#[derive(Clone)]
struct Change {
    label: String,
    before: Option<String>,
    after: String,
}

impl Change {
    fn between(label: impl Into<String>, before: impl ToString, after: impl ToString) -> Self {
        Self { label: label.into(), before: Some(before.to_string()), after: after.to_string() }
    }

    fn new(label: impl Into<String>, after: impl Into<String>) -> Self {
        Self { label: label.into(), before: None, after: after.into() }
    }
}

impl Preview {
    pub(super) fn build(
        session: &EditSession,
        selected: TreeRef,
        inputs: &Inputs,
        ops: &Value,
        mut load: impl FnMut(&SkillTooltipQuery) -> Result<SkillTooltipData, String>,
    ) -> Result<Self, String> {
        let mut draft = session.clone();
        apply(&mut draft, selected, inputs, ops)?;
        let before = session.build_commit_request();
        let after = draft.build_commit_request();
        let mut preview = Self::default();
        let mut cache = Vec::new();
        let mut cached_load = |query: &SkillTooltipQuery| {
            if let Some((_, data)) = cache.iter().find(|(key, _)| key == query) {
                return Ok(std::sync::Arc::clone(data));
            }
            let data = std::sync::Arc::new(load(query)?);
            cache.push((query.clone(), std::sync::Arc::clone(&data)));
            Ok(data)
        };
        let skill_ids = |r: &CommitRequest| {
            r.skills
                .iter()
                .map(|s| s.skill_id)
                .chain(r.skill_inserts.iter().map(|s| s.skill_id))
                .collect::<BTreeSet<_>>()
        };
        for id in skill_ids(&before).union(&skill_ids(&after)).copied() {
            let old = skill::record(session, inputs, id);
            let new = skill::record(&draft, inputs, id);
            if old == new {
                continue;
            }
            let Some(new) = new else { continue };
            let max_rank = skill::max_rank(&draft, &after, id);
            let changes = old.as_ref().map_or_else(Vec::new, |old| skill::changes(old, &new));
            let old = old
                .as_ref()
                .map(|record| skill::card(session, inputs, &before, record, max_rank, &mut cached_load))
                .transpose()?;
            let new = skill::card(&draft, inputs, &after, &new, max_rank, &mut cached_load)?;
            preview.skills.push(SkillChange { id, before: old, after: new, changes });
        }
        for db in &inputs.scaling {
            let old = session.pending_scaling(db);
            let new = draft.pending_scaling(db);
            let mut rows = Vec::new();
            for stat in Stat::ALL {
                let (a, b) = (old.base_stats.get(stat), new.base_stats.get(stat));
                if a != b {
                    rows.push(Change::between(format!("Base {}", stat.label()), a, b));
                }
            }
            for (a, b) in old.stage_bonuses.iter().zip(&new.stage_bonuses) {
                for stat in Stat::ALL {
                    if a.get(stat) != b.get(stat) {
                        rows.push(Change::between(
                            format!("Growth {} · {}", b.stage_index, stat.label()),
                            a.get(stat).normalize(),
                            b.get(stat).normalize(),
                        ));
                    }
                }
            }
            if !rows.is_empty() {
                let form = session.chain().and_then(|c| c.ordered().into_iter().find(|s| s.summon_id == db.summon_id));
                let title = form.map_or_else(
                    || format!("Summon #{}", db.summon_id),
                    |s| format!("{} · #{}", s.summon_name, s.summon_id),
                );
                preview.sections.push(Section { title, rows });
            }
        }
        for group in &after.random_groups {
            let old = session.overlay_group(group.group_id);
            if old == Some(group) {
                continue;
            }
            let names = |s: &EditSession, ids: &[i32]| {
                ids.iter().map(|&id| format!("{} (#{id})", s.skill_name(id))).collect::<Vec<_>>().join(", ")
            };
            let row = Change {
                label: "Candidates".into(),
                before: old.map(|g| names(session, g.skill_ids())),
                after: names(&draft, group.skill_ids()),
            };
            preview.sections.push(Section { title: format!("Random group #{}", group.group_id), rows: vec![row] });
        }
        for tree in draft.stages().iter().flat_map(|s| &s.trees) {
            let Some(original) = session.tree(tree.tree) else { continue };
            let mut rows = Vec::new();
            for row in &tree.rows {
                match original.row(row.uid) {
                    None => rows.push(Change::new(draft.skill_name(row.entry.skill_id), tree_details(&row.entry))),
                    Some(old) if row.entry != old.entry => {
                        for field in EntryField::ALL {
                            if old.entry.get(field) != row.entry.get(field) {
                                rows.push(Change::between(
                                    format!("#{} · {}", row.entry.skill_id, field.column()),
                                    old.entry.get(field),
                                    row.entry.get(field),
                                ));
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !rows.is_empty() {
                preview
                    .sections
                    .push(Section { title: format!("Form {} · Tree {}", tree.tree.stage, tree.tree.slot), rows });
            }
        }
        for summon in &after.summon_inserts {
            if before.summon_inserts.contains(summon) {
                continue;
            }
            let mut rows = vec![
                Change::new("Template", format!("{} · #{}", summon.source.summon_name, summon.source.summon_id)),
                Change::new(
                    "Skill trees",
                    if summon.spec.copy_skills { "Copy template skills" } else { "Start empty" },
                ),
            ];
            for skill in &summon.spec.skills {
                rows.push(Change::new(
                    draft.skill_name(skill.skill_id),
                    format!("Slot {} · {}", skill.slot, tree_details(&skill.entry(0))),
                ));
            }
            preview
                .sections
                .push(Section { title: format!("{} · #{}", summon.spec.name, summon.spec.summon_id), rows });
        }
        Ok(preview)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.skills.is_empty() && self.sections.is_empty()
    }

    pub(super) fn set_icon(&mut self, name: String, texture: TextureHandle) {
        self.generated = Some((name, texture));
    }
}

fn tree_details(entry: &SkillTreeEntry) -> String {
    let group = if entry.skill_group_id > 0 { format!(" · group #{}", entry.skill_group_id) } else { String::new() };
    format!(
        "Creature lv {} · job lv {} · ranks {}–{}{group}",
        entry.lv, entry.job_lv, entry.min_skill_lv, entry.max_skill_lv
    )
}

#[cfg(test)]
mod tests;
