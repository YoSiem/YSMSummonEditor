use crate::state::AppState;
use ysm_core::assistant::Inputs;
use ysm_core::session::TreeRef;
use ysm_data::{Result, SummonRepository};

pub struct ContextRequest(ysm_agent::context::ContextRequest);

impl ContextRequest {
    pub fn new(state: &AppState, tree: TreeRef, question: &str) -> Option<Self> {
        let aurumis = !state.demo && state.settings.database.engine == ysm_data::DatabaseEngine::MariaDb;
        ysm_agent::context::ContextRequest::new(&state.session, tree, state.selected_row, aurumis, question).map(Self)
    }
    pub(super) fn include_design(&mut self, design: &super::design::Design) {
        self.0.include_operations(&design.operations);
    }
    pub fn load(&self, repo: &mut dyn SummonRepository) -> Result<Inputs> {
        self.0.load(repo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use ysm_core::model::SkillTreeEntry;
    use ysm_core::random_group::RandomSkillGroup;
    use ysm_data::{InMemoryRepository, loader};
    #[test]
    fn selection_includes_late_signature_skills_random_candidates_and_two_unities() {
        let mut repo = InMemoryRepository::demo();
        let summon = repo.summon_by_id(1013).unwrap().unwrap();
        let mut bundle = loader::load_chain(&mut repo, &summon).unwrap();
        let tree = TreeRef::new(3, 1);
        let mut rows = Vec::new();
        for id in 200..230 {
            repo.insert_skill(id, if id == 229 { "Inferno Rush" } else { "Training" }, Some("Passive"));
            rows.push(SkillTreeEntry { skill_id: id, ..SkillTreeEntry::new_row(1, id - 199) });
        }
        let group = RandomSkillGroup::new(777, [40001, 40004, 40009, 40014, 40022]);
        rows[15].skill_group_id = 777;
        bundle.trees[2][0] = rows;
        bundle.skill_display.extend(repo.skill_display(&(200..230).collect::<Vec<_>>()).unwrap());
        bundle.skill_display.extend(repo.skill_display(group.skill_ids()).unwrap());
        bundle.random_groups.insert(777, group);
        repo.insert_skill(43000, "Unity of Wind", Some("Wind"));
        let mut state = AppState::new(Default::default(), true);
        state.session.load(bundle);
        let request = ContextRequest::new(&state, tree, "New Unity").unwrap();
        let inputs = request.load(&mut repo).unwrap();
        assert!(inputs.records.contains_key(&229));
        assert!(inputs.records.contains_key(&40023) && inputs.records.contains_key(&43000));
        assert!([40001, 40004, 40009, 40014, 40022].iter().filter(|id| inputs.records.contains_key(id)).count() >= 4);
    }

    #[test]
    #[ignore = "reads the selected summon, skill templates and referenced states from local MariaDB"]
    fn live_assistant_context_contains_damage_donors_and_unity_states() {
        let settings = ysm_data::SettingsStore::at_default_location().load().unwrap();
        let mut repo = ysm_data::SqlRepository::new(settings.database.clone()).unwrap();
        let mut state = AppState::new(settings, false);
        let selected = TreeRef::new(3, 1);
        let naga = repo
            .search_summons(&ysm_core::model::SummonListFilter {
                search_text: "Naga".into(),
                show_all_evolutions: false,
                ..Default::default()
            })
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        for id in [1803, 6003, naga.summon_id] {
            let summon = repo.summon_by_id(id).unwrap().unwrap();
            state.session.load(ysm_data::loader::load_chain(&mut repo, &summon).unwrap());
            let inputs = ContextRequest::new(&state, selected, "Design a Unity and five offensive skills")
                .unwrap()
                .load(&mut repo)
                .unwrap();
            let names: Vec<_> = inputs.displays.values().map(|d| d.skill_name.as_str()).collect();
            let unity_count = names.iter().filter(|name| name.to_lowercase().contains("unity")).count();
            eprintln!("summon {id}, {} states, examples {names:?}", inputs.states.len());
            assert!(unity_count >= 2);
            assert!(!inputs.states.is_empty());
            if id == 1803 {
                assert!(names.iter().any(|name| name.to_lowercase().contains("avalanche crush")));
            } else if id == 6003 {
                let groups: HashSet<_> = state
                    .session
                    .tree(selected)
                    .unwrap()
                    .rows
                    .iter()
                    .filter_map(|r| state.session.overlay_group(r.entry.skill_group_id))
                    .flat_map(|g| g.skill_ids().iter().copied())
                    .collect();
                assert!(inputs.records.keys().filter(|id| groups.contains(id)).count() >= 4);
            } else {
                assert!(names.iter().any(|name| {
                    ["falling stone", "sonic wave", "starfall"].iter().any(|n| name.to_lowercase().contains(n))
                }));
            }
        }
    }
}
