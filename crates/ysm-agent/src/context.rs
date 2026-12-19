use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use ysm_core::assistant::Inputs;
use ysm_core::commit::SkillUpdate;
use ysm_core::session::TreeRef;
use ysm_core::skill_tooltip::skill_tooltip_state_ids;
use ysm_data::skill_tooltips::SkillTooltipQuery;
use ysm_data::{Result, SummonRepository};

use ysm_core::session::EditSession;

pub struct ContextRequest {
    summon: i32,
    forms: Vec<i32>,
    skill_ids: Vec<i32>,
    staged_states: BTreeSet<i32>,
    updates: BTreeMap<i32, SkillUpdate>,
    selected_row: Option<u64>,
    aurumis_growth: bool,
    unity: bool,
    query: String,
}

struct Candidate {
    id: i32,
    named: bool,
    selected: bool,
    signature: bool,
    offensive: bool,
    group_member: bool,
    carrier: bool,
    scope: u8,
    level: i32,
}

impl ContextRequest {
    pub fn new(
        session: &EditSession,
        tree: TreeRef,
        selected_row: Option<u64>,
        aurumis_growth: bool,
        question: &str,
    ) -> Option<Self> {
        let chain = session.chain()?;
        let form = chain.stage(tree.stage)?;
        let query = question.to_lowercase();
        let explicit: HashSet<_> = numbers(&query).collect();
        let summon_name = form.summon_name.to_lowercase();
        let summon_words: Vec<_> =
            summon_name.split(|c: char| !c.is_alphanumeric()).filter(|word| word.chars().count() >= 4).collect();
        let mut candidates = Vec::new();
        let staged: HashSet<_> = session.pending_skill_displays().map(|d| d.skill_id).collect();
        for stage in session.stages() {
            for slot in &stage.trees {
                let scope = if slot.tree == tree {
                    0
                } else if stage.stage == tree.stage {
                    1
                } else {
                    2
                };
                for row in &slot.rows {
                    let mut candidate = |id, member| {
                        if id <= 0 || staged.contains(&id) {
                            return;
                        }
                        let display = session.skill_display(id);
                        let name = display.map_or(String::new(), |d| d.skill_name.to_lowercase());
                        let tip = display.and_then(|d| d.tooltip_markup.as_deref()).unwrap_or("").to_lowercase();
                        let offensive = ["damage", "strike", "pierc", "attack an enemy", "obraż", "atakuj"]
                            .iter()
                            .any(|word| tip.contains(word));
                        candidates.push(Candidate {
                            id,
                            named: explicit.contains(&id) || (!name.is_empty() && query.contains(&name)),
                            selected: scope == 0 && Some(row.uid) == selected_row,
                            signature: summon_words.iter().any(|word| name.contains(word)),
                            offensive,
                            group_member: member,
                            carrier: !member && row.entry.skill_group_id > 0,
                            scope,
                            level: row.entry.lv,
                        });
                    };
                    candidate(row.entry.skill_id, false);
                    if let Some(group) = session.overlay_group(row.entry.skill_group_id) {
                        for &id in group.skill_ids() {
                            candidate(id, true);
                        }
                    }
                }
            }
        }
        candidates.sort_by_key(|c| {
            (!c.named, !c.selected, c.scope, !c.signature, !c.offensive, c.carrier, Reverse(c.level), c.id)
        });
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        let mut pick = |category: &dyn Fn(&Candidate) -> bool, limit| {
            ids.extend(
                candidates.iter().filter(|c| category(c)).map(|c| c.id).filter(|&id| seen.insert(id)).take(limit),
            );
        };
        pick(&|c| c.named, 12);
        pick(&|c| c.selected && !c.group_member, 1);
        pick(&|c| c.signature, 3);
        pick(&|c| c.group_member, 4);
        pick(&|c| c.offensive && !c.carrier, 4);
        // Include different level bands even on large trees dominated by passives at level one.
        for band in [80..=i32::MAX, 40..=79, 20..=39, 0..=19] {
            pick(&|c| !c.carrier && band.contains(&c.level), 2);
        }
        pick(&|_| true, 12);
        ids.truncate(18);
        let staged_states = staged
            .into_iter()
            .filter_map(|id| session.pending_skill_record(id))
            .flat_map(|s| skill_tooltip_state_ids(&s))
            .collect();
        Some(Self {
            summon: form.summon_id,
            forms: chain.summon_ids(),
            skill_ids: ids,
            staged_states,
            updates: session.pending_skills().map(|u| (u.skill_id, u.clone())).collect(),
            selected_row,
            aurumis_growth,
            unity: query.contains("unit") || query.contains("jednoś") || query.contains("jednos"),
            query,
        })
    }

    /// Reload research donors referenced by the previous turn, including skills outside the selected chain.
    pub fn include_operations(&mut self, operations: &[serde_json::Value]) {
        for op in operations {
            for key in ["template_id", "skill_id"] {
                if let Some(id) = op.get(key).and_then(|v| v.as_i64()).and_then(|n| i32::try_from(n).ok()) {
                    self.skill_ids.push(id);
                }
            }
            if let Some(fields) = op["fields"].as_object() {
                for key in ["skill_id", "need_skill_id_1", "need_skill_id_2", "need_skill_id_3"] {
                    if let Some(id) = fields.get(key).and_then(|v| v.as_i64()).and_then(|n| i32::try_from(n).ok()) {
                        self.skill_ids.push(id);
                    }
                }
            }
            if let Some(skills) = op["skills"].as_array() {
                self.skill_ids.extend(
                    skills
                        .iter()
                        .filter_map(|s| s.as_i64().or_else(|| s["skill_id"].as_i64()))
                        .filter_map(|n| i32::try_from(n).ok()),
                );
            }
        }
    }

    pub fn load(&self, repo: &mut dyn SummonRepository) -> Result<Inputs> {
        let (next_skill_id, next_string_code) = repo.next_assistant_ids()?;
        let mut inputs = Inputs {
            next_skill_id,
            next_string_code,
            next_group_id: repo.next_random_group_id()?,
            selected_row: self.selected_row,
            aurumis_growth: self.aurumis_growth,
            summon_creation: Some(repo.summon_creation_context(self.summon)?),
            ..Inputs::default()
        };
        let mut ids = self.skill_ids.clone();
        // Exact numeric references can point outside the donor's tree.
        ids.extend(numbers(&self.query).take(6));
        if self.unity {
            ids.extend(repo.search_skills("Unity", 2)?.into_iter().map(|d| d.skill_id));
        }
        ids.sort_unstable();
        ids.dedup();
        inputs.displays.extend(repo.skill_display(&ids)?);
        let mut states = self.staged_states.clone();
        for &id in inputs.displays.keys() {
            let record = repo.skill_template(id)?;
            if let Some(update) = self.updates.get(&id) {
                let mut staged = record.clone();
                update.apply_to(&mut staged);
                states.extend(skill_tooltip_state_ids(&staged));
            } else {
                states.extend(skill_tooltip_state_ids(&record));
            }
            inputs.records.insert(id, record);
        }
        if !states.is_empty() {
            let query = SkillTooltipQuery { states: states.into_iter().collect(), ..Default::default() };
            inputs.states.extend(repo.skill_tooltip_data(&query)?.states);
        }
        for &id in &self.forms {
            let mut form = repo.stat_scaling(id)?;
            if self.aurumis_growth {
                // Aurumis keys growth by the actual form ID. Evolution IDs need not be consecutive.
                form.stage_bonuses = inputs
                    .scaling
                    .iter()
                    .chain(std::iter::once(&form))
                    .filter_map(|s| s.stage_bonuses.iter().find(|row| row.lookup_id == s.summon_id))
                    .cloned()
                    .collect();
            }
            inputs.scaling.push(form);
        }
        Ok(inputs)
    }
}

fn numbers(text: &str) -> impl Iterator<Item = i32> + '_ {
    text.split(|c: char| !c.is_ascii_digit()).filter_map(|s| s.parse::<i32>().ok()).filter(|n| *n > 0)
}
