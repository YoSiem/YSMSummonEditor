use ysm_core::model::SummonListFilter;
use ysm_core::scaling::aurumis_progression_at;
use ysm_core::skill_tooltip::{
    FORMULA_OFFSET, SkillTooltipInput, SkillTooltipResources, SkillTooltipState, build_skill_tooltip,
};
use ysm_core::tooltip;
use ysm_data::skill_tooltips::SkillTooltipQuery;
use ysm_data::{DatabaseEngine, SettingsStore, SqlRepository, SummonRepository, loader};

#[test]
#[ignore = "reads the local MariaDB settings and live database"]
fn loads_live_summons_and_their_resources() {
    let settings = SettingsStore::at_default_location().load().unwrap();
    assert_eq!(settings.database.engine, DatabaseEngine::MariaDb);
    let mut repo = SqlRepository::new(settings.database).unwrap();
    assert!(repo.test_connection().unwrap().contains("MariaDB"));

    let summons = repo
        .search_summons(&SummonListFilter {
            search_text: "6001".into(),
            include_non_form1: true,
            show_all_evolutions: false,
            ..Default::default()
        })
        .unwrap();
    let summon = &summons[0];
    assert_eq!(summon.summon_id, 6003);
    let chain = loader::load_chain(&mut repo, summon).unwrap();
    assert_eq!(chain.chain.summon_ids(), [6001, 6002, 6003]);
    let rows = repo.skill_tree_entries(summon.skill_tree_ids[0]).unwrap();
    let skill_id = rows.iter().find(|row| row.skill_id > 0).unwrap().skill_id;
    let group_id = rows.iter().find(|row| row.skill_group_id > 0).unwrap().skill_group_id;
    assert!(repo.skill_record(skill_id).unwrap().fields.len() > 100);
    let edited = repo.skill_edit_record(49006).unwrap();
    let var1 = edited.field("var1").unwrap();
    assert!(matches!(var1.kind, ysm_core::value::FieldKind::FixedDecimal { .. }));
    assert!(ysm_core::value::FieldValue::parse(var1.kind, "1073741824").is_err());
    assert_eq!(repo.search_skills(&skill_id.to_string(), 1).unwrap()[0].skill_id, skill_id);
    assert!(repo.random_groups(&[group_id]).unwrap().contains_key(&group_id));
    assert!(!repo.random_group_usage(&[group_id]).unwrap().is_empty());
    assert!(!repo.tree_usage(&[summon.skill_tree_ids[0]]).unwrap().is_empty());
    assert!(!repo.level_bonus_usage(&[summon.summon_id]).unwrap().is_empty());
    let forms: Vec<_> = chain.chain.summon_ids().into_iter().map(|id| repo.stat_scaling(id).unwrap()).collect();
    for (level, expected_stage, form) in [(49, 1, &forms[0]), (50, 2, &forms[1]), (100, 3, &forms[2])] {
        let (stage, preview) = aurumis_progression_at(&forms, level, &Default::default(), 0).unwrap();
        assert_eq!(stage, expected_stage);
        assert_eq!(preview.rows[0].base, form.base_stats.values[0]);
    }
    assert!(!repo.creature_enhance().unwrap().is_empty());

    let index = ysm_data::AssetIndex::build(std::path::Path::new(&settings.dump_folder_path));
    assert!(index.resolve(summon.face_file_name.as_deref().unwrap()).is_some());
    assert!(index.resolve(summon.illust_file_name.as_deref().unwrap()).is_some());
}

#[test]
#[ignore = "reads real SkillResource, StateResource and StringResource from local MariaDB"]
fn resolves_tooltips_for_summon_skills_from_live_game_data() {
    let settings = SettingsStore::at_default_location().load().unwrap();
    assert_eq!(settings.database.engine, DatabaseEngine::MariaDb);
    let mut repo = SqlRepository::new(settings.database).unwrap();
    for (skill_id, effect, name, state, attack_type) in
        [(49046, 30001, "Shuddering", 6006, "Physical attack"), (49006, 231, "Pixie Fireball", 145207, "Magic attack")]
    {
        let record = repo.skill_record(skill_id).unwrap();
        let mut query = SkillTooltipQuery::for_record(&record);
        query.include_state_index = true;
        assert_eq!(query.effect_type, effect);
        let data = repo.skill_tooltip_data(&query).unwrap();
        assert!(data.state_names.binary_search_by_key(&state, |(id, _)| *id).is_ok());
        assert!(
            data.states.get(&state).is_some_and(|(name, row)| !name.is_empty() && row.field("effect_type").is_some())
        );
        assert!(data.strings.contains_key(&(FORMULA_OFFSET + effect)));
        let string = |id| data.strings.get(&id).map(String::as_str);
        let state = |id| data.states.get(&id).map(|(name, fields)| SkillTooltipState { name, fields });
        let view = build_skill_tooltip(
            SkillTooltipInput {
                name: string(query.name_id).unwrap(),
                template: string(query.template_id).unwrap(),
                fields: &record,
                level: 5,
                enhance: 0,
                physical_attack: 1000.0,
                magic_attack: 1000.0,
                max_mp: 2000,
                current_mp: 2000,
                detail: true,
                next_level: false,
            },
            SkillTooltipResources {
                strings: &string,
                states: &state,
                item_name: data.item_name.as_deref(),
                enchant_skill: data.enchant_skill.as_ref(),
                name_id: None,
            },
        );
        let plain = tooltip::to_plain_text(&view.markup);
        assert!(plain.contains(name), "{skill_id}\n{plain}");
        assert!(plain.contains(attack_type), "{skill_id}\n{plain}");
        assert!(!plain.contains("#@") && !plain.contains("@#auto_tooltip"), "{skill_id}\n{plain}");
        assert!(plain.lines().count() > 4, "{skill_id}\n{plain}");
    }
}

#[test]
#[ignore = "reads the tooltip formulas of two live MariaDB skills"]
fn collects_reference_labels_for_a_different_linked_skill_effect() {
    let mut repo = SqlRepository::new(SettingsStore::at_default_location().load().unwrap().database).unwrap();
    let mut query = SkillTooltipQuery::for_record(&repo.skill_record(49046).unwrap());
    query.enchant_skill_id = 49006;
    let data = repo.skill_tooltip_data(&query).unwrap();
    assert_eq!(data.enchant_skill.unwrap().skill_id, 49006);
    for effect in [30001, 231] {
        let formula = &data.strings[&(FORMULA_OFFSET + effect)];
        assert!(
            ysm_core::skill_tooltip::formula_string_ids(formula).into_iter().all(|id| data.strings.contains_key(&id))
        );
    }
}
