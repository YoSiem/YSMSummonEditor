use super::*;
use serde_json::json;
use ysm_data::{InMemoryRepository, SummonRepository, loader};

#[test]
fn proposal_hover_uses_the_proposed_rank_cost_and_live_staged_baseline() {
    let mut db = InMemoryRepository::demo();
    db.insert_skill(40005, "Existing attack", Some("A simple attack."));
    let donor = db.summon_by_id(1013).unwrap().unwrap();
    let mut session = EditSession::new();
    session.load(loader::load_chain(&mut db, &donor).unwrap());
    let selected = TreeRef::new(3, 1);
    let (id, code) = db.next_assistant_ids().unwrap();
    let inputs = Inputs {
        records: [(40005, db.skill_template(40005).unwrap())].into(),
        displays: db.skill_display(&[40005]).unwrap().into_iter().collect(),
        scaling: vec![db.stat_scaling(donor.summon_id).unwrap()],
        next_skill_id: id,
        next_string_code: code,
        ..Default::default()
    };
    apply(&mut session,selected,&inputs,&json!([
        {"op":"edit_skill","skill_id":40005,"fields":{"cost_mp":75,"cost_mp_per_skl":0,"delay_cooltime":8,"delay_cooltime_per_skl":0}},
        {"op":"balance_stats","summon_id":1013,"base":{"str":91},"growth":{"3":{"str":0.25}}}
    ])).unwrap();
    let baseline = session.build_commit_request();
    let ops = json!([
        {"op":"edit_skill","skill_id":40005,"fields":{"cost_mp":92,"delay_cooltime":11}},
        {"op":"create_skill","skill_id":id,"template_id":40005,"name":"Nova","tooltip":"A plain description.","fields":{"cost_mp":20,"cost_mp_per_skl":3,"var1":37}},
        {"op":"assign_skill","skill_id":id,"max_skill_lv":5},
        {"op":"balance_stats","summon_id":1013,"base":{"str":105},"growth":{"3":{"str":0.67}}}
    ]);
    let p = Preview::build(&session, selected, &inputs, &ops, |q| db.skill_tooltip_data(q).map_err(|e| e.to_string()))
        .unwrap();
    assert_eq!(session.build_commit_request(), baseline);
    assert!(session.pending_skill_record(id).is_none());
    let edited = p.skills.iter().find(|s| s.id == 40005).unwrap();
    let old = edited.before.as_ref().unwrap();
    assert_eq!(old.ranks.len(), edited.after.ranks.len());
    assert!(old.ranks[0].contains("MP 75") && old.ranks[0].contains("Cool Time 8"));
    assert!(edited.after.ranks[0].contains("MP 92") && edited.after.ranks[0].contains("Cool Time 11"));
    let new = p.skills.iter().find(|s| s.id == id).unwrap();
    assert!(new.before.is_none());
    assert_eq!(new.after.name, "Nova");
    assert!(new.after.ranks[4].contains("MP 35") && new.after.ranks[4].contains("A plain description."));
    assert!(new.after.parameters.iter().any(|(_, value)| value == "37"));
    let rows = p.sections.iter().flat_map(|s| &s.rows).collect::<Vec<_>>();
    assert!(rows.iter().any(|r| r.label == "Base STR" && r.before.as_deref() == Some("91") && r.after == "105"));
    assert!(
        rows.iter().any(|r| r.label == "Growth 3 · STR" && r.before.as_deref() == Some("0.25") && r.after == "0.67")
    );
    assert!(Preview::build(&session, selected, &inputs, &ops, |_| Err("Offline".into())).is_err());
    assert_eq!(session.build_commit_request(), baseline);
}

#[test]
fn hovering_two_unsaved_skills_from_one_donor_shows_their_own_game_formula() {
    use crate::textures::TextureStore;
    use egui_kittest::{Harness, kittest::Queryable};
    use ysm_core::skill_tooltip::FORMULA_OFFSET;

    let mut db = InMemoryRepository::demo();
    let summon = db.summon_by_id(1013).unwrap().unwrap();
    let mut session = EditSession::new();
    session.load(loader::load_chain(&mut db, &summon).unwrap());
    let (first, code) = db.next_assistant_ids().unwrap();
    let second = first + 1;
    let inputs = Inputs {
        records: [(40005, db.skill_template(40005).unwrap())].into(),
        next_skill_id: first,
        next_string_code: code,
        ..Default::default()
    };
    let ops = json!([
        {"op":"create_skill","skill_id":first,"template_id":40005,"name":"Amber lance","tooltip":"Launches amber.","fields":{"var1":17}},
        {"op":"create_skill","skill_id":second,"template_id":40005,"name":"Blue lance","tooltip":"Launches ice.","fields":{"var1":31}},
        {"op":"assign_skill","skill_id":first,"max_skill_lv":5},
        {"op":"assign_skill","skill_id":second,"max_skill_lv":5}
    ]);
    let mut queried = Vec::new();
    let preview = Preview::build(&session, TreeRef::new(3, 1), &inputs, &ops, |q| {
        queried.push(q.name_id);
        let mut data = db.skill_tooltip_data(q).map_err(|e| e.to_string())?;
        data.strings.insert(FORMULA_OFFSET + q.effect_type, "rep($1558, '#@value@#', int(fx.v1*slv))".into());
        if q.extra_strings.contains(&1558) {
            data.strings.insert(1558, "Deals #@value@# magic damage".into());
        }
        Ok(data)
    })
    .unwrap();
    assert!(queried.contains(&code) && queried.contains(&(code + 2)));
    assert!(session.build_commit_request().is_empty());
    assert!(db.skill_record(first).is_err() && db.skill_record(second).is_err());
    assert!(preview.skills[0].after.ranks[4].contains("Deals 85 magic damage"), "{}", preview.skills[0].after.ranks[4]);
    assert!(preview.skills[1].after.ranks[4].contains("Deals 155 magic damage"));

    let mut textures = None;
    let mut harness = Harness::builder().with_size([850., 700.]).build_ui(move |ui| {
        let Some(textures) = &mut textures else {
            crate::theme::apply(ui.ctx());
            ui.ctx().all_styles_mut(|s| s.interaction.tooltip_delay = 0.);
            textures = Some(TextureStore::new(ui.ctx()));
            return;
        };
        preview.show(ui, textures);
    });
    harness.run_steps(3);
    harness.get_all_by_label("Amber lance").next().unwrap().hover();
    harness.run();
    harness.get_by_label_contains("Deals 85 magic damage");
    harness.get_all_by_label("Blue lance").next().unwrap().hover();
    harness.run();
    harness.get_by_label_contains("Deals 155 magic damage");
}

#[test]
#[ignore = "reads the local MariaDB damage formula and renders an unsaved skill"]
fn live_formula_renders_for_a_new_discussion_skill_without_saving() {
    use ysm_data::{DatabaseEngine, SettingsStore, SqlRepository};
    let database = SettingsStore::at_default_location().load().unwrap().database;
    assert_eq!(database.engine, DatabaseEngine::MariaDb);
    let mut repo = SqlRepository::new(database).unwrap();
    let mut session = EditSession::new();
    let summon = repo.summon_by_id(6003).unwrap().unwrap();
    session.load(loader::load_chain(&mut repo, &summon).unwrap());
    let (id, code) = repo.next_assistant_ids().unwrap();
    let inputs = Inputs {
        records: [(49006, repo.skill_template(49006).unwrap())].into(),
        next_skill_id: id,
        next_string_code: code,
        ..Default::default()
    };
    let ops = json!([
        {"op":"create_skill","skill_id":id,"template_id":49006,"name":"Test flare","tooltip":"Simulated fire.","fields":{"cost_mp":66,"cost_mp_per_skl":1,"delay_cooltime":9,"delay_cooltime_per_skl":0}},
        {"op":"assign_skill","skill_id":id,"max_skill_lv":5}
    ]);
    let preview = Preview::build(&session, TreeRef::new(3, 1), &inputs, &ops, |q| {
        repo.skill_tooltip_data(q).map_err(|e| e.to_string())
    })
    .unwrap();
    let text = ysm_core::tooltip::to_plain_text(&preview.skills[0].after.ranks[4]);
    for word in ["Test flare", "Simulated fire.", "Magic attack", "71", "9"] {
        assert!(text.contains(word), "{text}");
    }
    assert!(!text.contains("#@"), "{text}");
    assert!(session.build_commit_request().is_empty());
    assert!(matches!(repo.skill_record(id), Err(ysm_data::DataError::NotFound(_))));
}
