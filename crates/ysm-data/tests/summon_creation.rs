use ysm_core::commit::StringInsert;
use ysm_core::session::EditSession;
use ysm_core::summon_creation::{SummonSkill, SummonSpec};
use ysm_data::{InMemoryRepository, SummonRepository};

#[test]
fn staged_variant_copies_independent_resources_and_rolls_back_collisions() {
    let mut db = InMemoryRepository::demo();
    let ctx = db.summon_creation_context(1203).unwrap();
    let source = ctx.template.clone();
    let mut session = EditSession::new();
    let spec: SummonSpec = serde_json::from_value(serde_json::json!({
        "template_id": source.summon_id, "summon_id": ctx.next_summon_id,
        "name": "Storm 'Sentinel'", "copy_skills": true,
        "skills": [{"skill_id": 40005, "slot": 2, "level": 27, "job_lv": 12, "min_skill_lv": 1, "max_skill_lv": 5}]
    }))
    .unwrap();
    session.stage_summon(&ctx, &spec).unwrap();
    assert!(session.undo());
    assert!(session.build_commit_request().is_empty());
    assert!(session.redo());
    let mut request = session.build_commit_request();
    let review = ysm_core::review::build_review_rows(&session, &request);
    assert!(
        review
            .iter()
            .any(|r| r.field == "Skill #40005" && r.after == "Creature level 27 · job level 12 · skill ranks 1–5")
    );
    db.commit(&request).unwrap();
    let created = db.summon_by_id(spec.summon_id).unwrap().unwrap();
    assert_eq!(created.summon_name, spec.name);
    assert_ne!(created.card_id, source.card_id);
    assert_ne!(created.stat_id, source.stat_id);
    assert_eq!(created.evolve_target, 0);
    assert_eq!(created.form, 1);
    for (old, new) in source.skill_tree_ids.into_iter().zip(created.skill_tree_ids) {
        if old != 0 {
            assert_ne!(new, old);
            assert_eq!(db.skill_tree_entries(new).unwrap().len(), db.skill_tree_entries(old).unwrap().len());
        }
    }
    let added = db.skill_tree_entries(created.skill_tree_ids[1]).unwrap();
    assert_eq!((added[0].skill_id, added[0].lv), (40005, 27));
    assert_eq!((added[0].min_skill_lv, added[0].max_skill_lv, added[0].job_lv), (1, 5, 12));
    request.string_inserts.clear();
    request.string_inserts.push(StringInsert { code: 280000, value: "Rollback".into() });
    assert!(db.commit(&request).is_err());
    request.summon_inserts.clear();
    db.commit(&request).unwrap();
    assert!(db.commit(&request).is_err());
    assert_eq!(db.summon_by_id(source.summon_id).unwrap().unwrap(), source);
}

#[test]
fn fresh_summon_accepts_new_skill_and_keeps_empty_trees_independent_on_mixed_save() {
    use ysm_core::assistant::{Inputs, apply};
    use ysm_core::commit::TreeCommit;
    use ysm_core::session::TreeRef;
    use ysm_data::loader::load_chain;
    let mut db = InMemoryRepository::demo();
    let ctx = db.summon_creation_context(1203).unwrap();
    let mut session = EditSession::new();
    session.load(load_chain(&mut db, &ctx.template).unwrap());
    let (skill_id, next_string_code) = db.next_assistant_ids().unwrap();
    let inputs = Inputs {
        records: [(40005, db.skill_template(40005).unwrap())].into(),
        next_skill_id: skill_id,
        next_string_code,
        summon_creation: Some(ctx.clone()),
        ..Default::default()
    };
    let operations = serde_json::json!([
       {"op":"create_skill","skill_id":skill_id,"template_id":40005,"name":"Solar Flare","tooltip":"Hits nearby enemies."},
       {"op":"create_summon","template_id":1203,"summon_id":ctx.next_summon_id,"name":"Fresh","copy_skills":false,
        "skills":[{"skill_id":skill_id,"slot":3}]}
    ]);
    apply(&mut session, TreeRef::new(3, 1), &inputs, &operations).unwrap();
    let mut request = session.build_commit_request();
    request.trees.push(TreeCommit {
        summon_id: 1203,
        slot: 1,
        original_tree_id: ctx.template.skill_tree_ids[0],
        entries: Vec::new(),
        clone_if_shared: true,
    });
    let counts = db.commit(&request).unwrap();
    assert_eq!((counts.inserted_summons, counts.inserted_skills, counts.inserted_strings), (1, 1, 3));
    let created = db.summon_by_id(ctx.next_summon_id).unwrap().unwrap();
    let source = db.summon_by_id(1203).unwrap().unwrap();
    assert!(created.skill_tree_ids[0] > 0);
    assert!(!created.skill_tree_ids.contains(&source.skill_tree_ids[0]));
    assert!(db.skill_tree_entries(created.skill_tree_ids[0]).unwrap().is_empty());
    let rows = db.skill_tree_entries(created.skill_tree_ids[2]).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].skill_id, skill_id);
    assert_eq!((rows[0].min_skill_lv, rows[0].max_skill_lv, rows[0].job_lv), (1, 1, 1));
    session.load(load_chain(&mut db, &created).unwrap());
    assert_eq!(session.skill_name(skill_id), "Solar Flare");
}

#[test]
fn invalid_rank_or_job_level_leaves_the_original_proposal_unstaged() {
    let mut db = InMemoryRepository::demo();
    let ctx = db.summon_creation_context(1203).unwrap();
    for (min_skill_lv, max_skill_lv, job_lv) in [(0, 5, 0), (6, 5, 0), (1, 51, 0), (1, 5, -1), (1, 5, 256)] {
        let spec = SummonSpec {
            template_id: ctx.template.summon_id,
            summon_id: ctx.next_summon_id,
            name: "Storm".into(),
            copy_skills: false,
            skills: vec![SummonSkill { skill_id: 40005, slot: 1, level: 20, min_skill_lv, max_skill_lv, job_lv }],
        };
        let mut session = EditSession::new();
        assert!(session.stage_summon(&ctx, &spec).is_err());
        assert!(session.build_commit_request().is_empty());
    }
}
