use super::*;
use crate::model::{LevelBonusStage, StatBlock};
use crate::session::test_support::loaded;
use crate::value::SkillField;

fn inputs() -> Inputs {
    let record = |skill_id| SkillRecord {
        skill_id,
        fields: ["text_id", "tooltip_id", "var1", "var2", "state_id", "state_level_per_skl", "state_second"]
            .into_iter()
            .map(|name| SkillField { name: name.into(), kind: FieldKind::I32, value: FieldValue::I32(5) })
            .collect(),
    };
    Inputs {
        next_skill_id: 5001,
        next_string_code: 60100,
        next_group_id: 1000,
        records: [100, 101].map(|id| (id, record(id))).into(),
        displays: [100, 101]
            .map(|id| {
                (
                    id,
                    SkillDisplay {
                        skill_id: id,
                        skill_name: format!("Unity {id}"),
                        icon_file_name: None,
                        tooltip_markup: None,
                    },
                )
            })
            .into(),
        scaling: vec![StatScalingSnapshot {
            summon_id: 1,
            stat_id: 1,
            evolve_type: 1,
            growth_depth: 1,
            base_stats: StatBlock::zero(1),
            stage_bonuses: vec![LevelBonusStage {
                stage_index: 1,
                lookup_id: 1,
                values: [crate::Decimal::ONE; 7],
                exists_in_db: true,
            }],
        }],
        ..Default::default()
    }
}

#[test]
fn five_named_skills_one_group_and_scaling_are_a_single_undo() {
    let selected = TreeRef::new(1, 1);
    let mut session = loaded();
    let inputs = inputs();
    let mut ops: Vec<_> = (5001..5006)
        .map(|id| {
            json!({"op":"create_skill","skill_id":id,"template_id":100,
        "name":format!("Unity {id}"),"tooltip":"Raises attack","fields":{"var1":id-5000}})
        })
        .collect();
    ops.extend([
        json!({"op":"create_group","group_id":1000,"skills":[5001,5002,5003,5004,5005]}),
        json!({"op":"assign_skill","skill_id":100,"level":10,"max_skill_lv":5,"group_id":1000}),
        json!({"op":"balance_stats","summon_id":1,"base":{"vit":4},"growth":{"1":{"dex":1.25}}}),
    ]);
    apply(&mut session, selected, &inputs, &Value::Array(ops)).unwrap();
    let request = session.build_commit_request();
    assert_eq!(request.skill_inserts.len(), 5);
    assert_eq!(request.string_inserts.len(), 10);
    assert_eq!(request.random_groups[0].skill_ids(), &[5001, 5002, 5003, 5004, 5005]);
    assert!(request.trees[0].entries.iter().any(|e| e.skill_group_id == 1000 && e.max_skill_lv == 5 && e.lv == 10));
    assert_eq!(request.stats[0].stats.get(Stat::Vit), 4);
    assert_eq!(request.level_bonuses[0].values[Stat::Dex.index()], crate::Decimal::new(125, 2));
    assert_eq!(session.skill_name(5001), "Unity 5001");
    assert_eq!(context(&session, selected, &inputs)["next_skill_id"], 5006);
    assert!(session.undo());
    assert!(session.build_commit_request().is_empty());
    assert!(session.redo());
    assert_eq!(session.build_commit_request(), request);
}

#[test]
fn failed_batch_preserves_staged_edits_and_their_history() {
    let selected = TreeRef::new(1, 1);
    let mut session = loaded();
    let inputs = inputs();
    apply(&mut session, selected, &inputs, &json!([{"op":"edit_skill","skill_id":100,"fields":{"var1":7}}])).unwrap();
    let initial = session.build_commit_request();
    assert!(
        apply(
            &mut session,
            selected,
            &inputs,
            &json!([
                {"op":"edit_skill","skill_id":100,"fields":{"var2":9}},
                {"op":"assign_skill","skill_id":100,"slot":3}
            ])
        )
        .is_err()
    );
    assert_eq!(session.build_commit_request(), initial);
    apply(&mut session, selected, &inputs, &json!([{"op":"edit_skill","skill_id":100,"fields":{"var2":11}}])).unwrap();
    assert_eq!(session.build_commit_request().skills[0].changes.len(), 2);
    assert!(session.undo());
    assert_eq!(session.build_commit_request(), initial);
    assert!(session.undo());
    assert!(session.build_commit_request().is_empty());
}

#[test]
fn two_unity_examples_include_staged_field_values() {
    let mut session = loaded();
    let mut inputs = inputs();
    inputs.states.insert(
        5,
        (
            "Shared ward".into(),
            SkillRecord {
                skill_id: 5,
                fields: vec![
                    SkillField { name: "effect_type".into(), kind: FieldKind::I32, value: FieldValue::I32(1) },
                    SkillField { name: "value_0".into(), kind: FieldKind::I32, value: FieldValue::I32(16) },
                ],
            },
        ),
    );
    session.ingest_skill_display(inputs.displays.values().cloned());
    let tree = TreeRef::new(1, 1);
    apply(&mut session, tree, &inputs, &json!([{"op":"edit_skill","skill_id":100,"fields":{"var2":12}}])).unwrap();
    let prompt = context(&session, tree, &inputs);
    assert_eq!(prompt["unity_skill_ids"], json!([100, 101]));
    assert_eq!(prompt["skill_examples"][0]["fields"]["var2"], "12");
    assert_eq!(prompt["skill_examples"][1]["fields"]["state_id"], "5");
    assert_eq!(prompt["skill_examples"][1]["state_ids"], json!([5]));
    assert_eq!(prompt["states"]["5"]["fields"]["value_0"], "16");
    assert_eq!(prompt["states"]["5"]["name"], "Shared ward");
    let clone = json!([{"op":"create_skill","skill_id":5001,"template_id":100,"name":"New Unity",
        "tooltip":"Extended state","fields":{"state_second":9}}]);
    apply(&mut session, tree, &inputs, &clone).unwrap();
    let new_skill = session.pending_skill_record(5001).unwrap();
    assert_eq!(new_skill.field("state_id").unwrap().value, FieldValue::I32(5));
    assert_eq!(new_skill.field("state_second").unwrap().value, FieldValue::I32(9));
    assert_eq!(new_skill.field("var2").unwrap().value, FieldValue::I32(12));
}

#[test]
fn executable_donor_fields_are_inherited_but_never_exposed_or_edited() {
    let mut session = loaded();
    let tree = TreeRef::new(1, 1);
    let mut inputs = inputs();
    session.ingest_skill_display(inputs.displays.values().cloned());
    let field = SkillField {
        name: "Script_Text".into(),
        kind: FieldKind::Text,
        value: FieldValue::Text("donor function".into()),
    };
    inputs.records.get_mut(&100).unwrap().fields.push(field.clone());
    let text = context(&session, tree, &inputs).to_string().to_lowercase();
    assert!(!text.contains("script_text") && !text.contains("donor function"));
    assert!(
        apply(
            &mut session,
            tree,
            &inputs,
            &json!([{"op":"edit_skill","skill_id":100,"fields":{"script_text":"replacement"}}])
        )
        .is_err()
    );
    apply(
        &mut session,
        tree,
        &inputs,
        &json!([{"op":"create_skill","skill_id":5001,"template_id":100,"name":"New","tooltip":"Description"}]),
    )
    .unwrap();
    assert_eq!(session.pending_skill_record(5001).unwrap().field("script_text"), Some(&field));
}

#[test]
fn operation_reference_is_derived_from_the_parser_and_allows_job_level_assignment() {
    let schema = operation_help(&json!({"op":"assign_skill"})).unwrap();
    assert!(schema["properties"].get("job_lv").is_some());
    assert_eq!(schema["additionalProperties"], false);
    for op in [
        "create_skill",
        "edit_skill",
        "create_group",
        "update_group",
        "assign_skill",
        "edit_row",
        "balance_stats",
        "create_summon",
    ] {
        assert!(operation_help(&json!({"op":op})).is_ok(), "{op}");
    }
    assert!(operation_help(&json!({"op":"execute_script"})).is_err());
}
