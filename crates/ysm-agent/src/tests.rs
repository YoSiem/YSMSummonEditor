use super::*;
use ysm_core::commit::{CommitRequest, StatCommit};
use ysm_core::model::StatBlock;
use ysm_data::InMemoryRepository;

fn workspace() -> AgentWorkspace {
    AgentWorkspace::new(Box::new(InMemoryRepository::demo()))
}
fn draft(slot: u8, ops: Value) -> Value {
    json!({"draft":{"version":1,"summon_id":1013,"stage":3,"slot":slot,"title":"Test draft","operations":ops}})
}
fn stat_draft() -> Value {
    draft(1, json!([{"op":"balance_stats","summon_id":1013,"base":{"vit":80}}]))
}

#[test]
fn review_token_is_portable_and_commits_exactly_once() {
    let mut a = workspace();
    let d = stat_draft();
    let mut b = workspace();
    for w in [&mut a, &mut b] {
        assert_eq!(w.call("stage_proposal", &d).unwrap()["status"], "staged");
    }
    let token = a.call("review_changes", &json!({})).unwrap()["token"].clone();
    assert_eq!(b.call("review_changes", &json!({})).unwrap()["token"], token);
    assert!(a.call("commit_changes", &json!({"token":"wrong"})).is_err());
    assert!(
        a.call("export_sql", &json!({"token":token,"dialect":"mariadb"})).unwrap()["sql"]
            .as_str()
            .unwrap()
            .contains("UPDATE StatResource")
    );
    let receipt = b.call("commit_changes", &json!({"token":token})).unwrap();
    assert_eq!(receipt["verified"], true, "{receipt}");
    assert_eq!(b.call("inspect_selection", &json!({"section":"stats"})).unwrap()["scaling"][2]["base"]["vit"], 80);
    assert!(b.call("commit_changes", &json!({"token":token})).is_err());
}

#[test]
fn stale_database_rejects_commit_and_preserves_the_other_writer() {
    let mut w = workspace();
    let d = stat_draft();
    w.call("stage_proposal", &d).unwrap();
    let token = w.call("review_changes", &json!({})).unwrap()["token"].clone();
    // Another editor changed the actual target after the first editor reviewed it.
    let mut stats = w.repo.stat_scaling(1013).unwrap().base_stats.values;
    stats[1] = 75;
    w.repo
        .commit(&CommitRequest {
            stats: vec![StatCommit {
                summon_id: 1013,
                original_stat_id: 1013,
                stats: StatBlock { id: 1013, values: stats },
                clone_if_shared: false,
            }],
            ..Default::default()
        })
        .unwrap();
    assert!(w.call("commit_changes", &json!({"token":token})).is_err());
    assert_eq!(w.repo.stat_scaling(1013).unwrap().base_stats.values[1], 75);
}

#[test]
fn invalid_revision_and_wrong_target_preserve_staged_work() {
    let mut w = workspace();
    let placed = w.call("stage_proposal", &stat_draft()).unwrap();
    let mut bad = stat_draft();
    bad["draft"]["assertions"] = json!([{"path":"/stats/1013/base/vit","equals":10}]);
    let error = w.call("stage_proposal", &bad).unwrap_err();
    assert!(error.contains("actual") && error.contains("80"));
    assert!(w.call("select_target", &json!({"summon_id":1023})).is_err());
    let view = w.call("review_changes", &json!({})).unwrap();
    assert_eq!(placed["draft"], view["draft"]);
    assert_eq!(w.repo.stat_scaling(1013).unwrap().base_stats.values[1], 46);
}

#[test]
fn shared_tree_requires_choice_and_clones_only_the_bound_slot() {
    let mut w = workspace();
    let shared = w.repo.summon_by_id(1013).unwrap().unwrap().skill_tree_ids[3];
    let old = w.repo.skill_tree_entries(shared).unwrap();
    let d = draft(4, json!([{"op":"assign_skill","skill_id":40003,"level":82}]));
    w.call("stage_proposal", &d).unwrap();
    let view = w.call("review_changes", &json!({})).unwrap();
    assert_eq!(view["question"]["kind"], "shared_tree");
    assert!(w.call("answer_review", &json!({"token":view["token"],"answer":"continue"})).is_err());
    let ready = w.call("answer_review", &json!({"token":view["token"],"answer":"clone"})).unwrap();
    assert_eq!(ready["status"], "ready");
    let saved = w.call("commit_changes", &json!({"token":ready["token"]})).unwrap();
    assert_eq!(saved["verified"], true);
    assert_eq!(w.repo.skill_tree_entries(shared).unwrap(), old);
    assert_ne!(w.repo.summon_by_id(1013).unwrap().unwrap().skill_tree_ids[3], shared);
}

#[test]
fn draft_row_selector_round_trips_across_different_session_uids() {
    let mut w = workspace();
    w.call("select_target", &json!({"summon_id":1013})).unwrap();
    let tree = w.call("inspect_selection", &json!({"section":"tree"})).unwrap();
    let uid = tree["rows"][0]["uid"].clone();
    let staged =
        w.call("stage_proposal", &draft(1, json!([{"op":"edit_row","uid":uid,"fields":{"job_lv":88}}]))).unwrap();
    let exported: DraftFile = serde_json::from_value(staged["draft"].clone()).unwrap();
    assert!(exported.operations[0].get("uid").is_none());
    let repo = w.repo.as_mut();
    let base = repo.summon_by_id(1013).unwrap().unwrap();
    let mut other = EditSession::new();
    other.load(loader::load_chain(repo, &base).unwrap());
    other.load(loader::load_chain(repo, &base).unwrap());
    let resolved = exported.resolved_operations(&other).unwrap();
    assert_ne!(resolved[0]["uid"], uid);
    let inputs = load_draft(&other, exported.tree(), &exported, repo).unwrap();
    assistant::apply(&mut other, exported.tree(), &inputs, &json!(resolved)).unwrap();
    assert_eq!(other.tree(exported.tree()).unwrap().rows[0].entry.job_lv, 88);
}

#[test]
#[ignore = "read-only headless review and SQL export against configured MariaDB"]
fn configured_review_uses_the_real_engine_without_a_write() {
    use ysm_data::{DatabaseEngine, SettingsStore, SqlRepository};
    let db = SettingsStore::at_default_location().load().unwrap().database;
    assert_eq!(db.engine, DatabaseEngine::MariaDb);
    let mut w = AgentWorkspace::new(Box::new(SqlRepository::new(db).unwrap()));
    let before = w.repo.stat_scaling(1803).unwrap().base_stats;
    let mut p = stat_draft();
    p["draft"]["summon_id"] = json!(1803);
    p["draft"]["operations"][0]["summon_id"] = json!(1803);
    p["draft"]["operations"][0]["base"]["vit"] = json!(before.values[1] + 1);
    w.call("stage_proposal", &p).unwrap();
    let mut view = w.call("review_changes", &json!({})).unwrap();
    while view["status"] == "question" {
        let options = view["question"]["options"].as_array().unwrap();
        let choice = options.iter().find(|s| s.as_str() == Some("clone")).unwrap_or(&options[0]);
        view = w.call("answer_review", &json!({"token":view["token"],"answer":choice})).unwrap();
    }
    let script = w.call("export_sql", &json!({"token":view["token"]})).unwrap();
    assert_eq!(script["dialect"], "mariadb");
    assert!(script["sql"].as_str().unwrap().contains("StatResource"));
    assert_eq!(w.repo.stat_scaling(1803).unwrap().base_stats, before);
}

#[test]
fn icon_draft_exports_exact_pixels_and_reports_database_asset_boundary() {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let mut w = workspace();
    let mut d = stat_draft();
    d["draft"]["icon"] = json!({"name":"ai_icon_shield","rows":vec!["f".repeat(16);16],"palette":["000000","88AAFF"]});
    assert!(w.call("preview_proposal", &d).is_err());
    d["draft"]["icon"]["rows"] = json!(vec!["1".repeat(16); 16]);
    d["draft"]["title"] = json!("Północna tarcza");
    d["draft"]["assertions"] = json!([{"path":"/icon/width","equals":64}]);
    let stage = w.call("stage_proposal", &d).unwrap();
    let exported = w.call("export_icon", &json!({})).unwrap();
    assert_eq!(exported["name"], "ai_icon_shield.png");
    let bytes = base64::engine::general_purpose::STANDARD.decode(exported["png_base64"].as_str().unwrap()).unwrap();
    assert_eq!(&bytes[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    assert_eq!(stage["facts"]["icon"]["sha256"], format!("{:x}", Sha256::digest(&bytes)));
    let token = w.call("review_changes", &json!({})).unwrap()["token"].clone();
    let receipt = w.call("commit_changes", &json!({"token":token})).unwrap();
    assert_eq!(receipt["verified"], true);
    assert_eq!(receipt["client_icon"]["status"], "requires_client_export");
}

#[test]
fn created_summon_readback_covers_cloned_trees_card_stats_and_added_skill() {
    let mut w = workspace();
    let draft = draft(
        1,
        json!([{"op":"create_summon","template_id":1013,"summon_id":91001,"name":"Aegis","skills":[{"skill_id":40001,"slot":2,"level":20,"max_skill_lv":4}]}]),
    );
    w.call("stage_proposal", &draft).unwrap();
    let token = w.call("review_changes", &json!({})).unwrap()["token"].clone();
    let receipt = w.call("commit_changes", &json!({"token":token})).unwrap();
    assert_eq!(receipt["verified"], true, "{receipt}");
    for kind in ["summon", "summon_tree", "summon_base_stats", "summon_growth"] {
        assert!(
            receipt["verification"]["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["kind"] == kind && c["matches"] == true)
        );
    }
}
