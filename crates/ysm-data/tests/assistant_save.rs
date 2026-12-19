use serde_json::json;
use ysm_core::assistant::{Inputs, apply};
use ysm_core::random_group::RandomSkillGroup;
use ysm_core::session::{EditSession, TreeRef};
use ysm_core::sql_script::{render_mariadb_script, render_script};
use ysm_data::{InMemoryRepository, SummonRepository, loader::load_chain};

#[test]
fn new_named_skill_and_random_group_survive_save_and_reload() {
    let mut repo = InMemoryRepository::demo();
    let summon = repo.summon_by_id(1013).unwrap().unwrap();
    let tree = TreeRef::new(3, 1);
    let mut session = EditSession::new();
    session.load(load_chain(&mut repo, &summon).unwrap());
    let (id, code) = repo.next_assistant_ids().unwrap();
    let group_id = repo.next_random_group_id().unwrap();
    let inputs = Inputs {
        records: [(40023, repo.skill_template(40023).unwrap())].into(),
        next_skill_id: id,
        next_string_code: code,
        next_group_id: group_id,
        ..Default::default()
    };
    apply(&mut session, tree, &inputs, &json!([
        {"op":"create_skill","skill_id":id,"template_id":40023,"name":"New Unity","tooltip":"Shares magic power","fields":{"var1":8}},
        {"op":"create_group","group_id":group_id,"skills":[id]},
        {"op":"assign_skill","skill_id":40023,"group_id":group_id,"level":44}
    ])).unwrap();
    let request = session.build_commit_request();
    let sql = render_script(&request, "test");
    assert!(!sql.contains("UPDATE [SummonRandomSkillResource]"));
    assert!(!render_mariadb_script(&request, "test").contains("ON DUPLICATE KEY UPDATE use_code"));

    let mut concurrent = repo.clone();
    concurrent.insert_random_group(RandomSkillGroup::new(group_id, [40002]));
    assert!(concurrent.commit(&request).is_err());
    assert_eq!(concurrent.random_groups(&[group_id]).unwrap()[&group_id].skill_ids(), &[40002]);
    assert!(concurrent.skill_record(id).is_err());

    repo.commit(&request).unwrap();
    session.load(load_chain(&mut repo, &summon).unwrap());
    assert_eq!(session.skill_name(id), "New Unity");
    assert_eq!(session.skill_display(id).unwrap().tooltip_markup.as_deref(), Some("Shares magic power"));
    assert_eq!(session.overlay_group(group_id).unwrap().skill_ids(), &[id]);
    assert!(session.tree(tree).unwrap().rows.iter().any(|r| r.entry.lv == 44 && r.entry.skill_group_id == group_id));
}
