use mysql::prelude::Queryable;
use rust_decimal::Decimal;
use ysm_core::commit::{FieldChange, LevelBonusUpsert, SkillInsert, SkillUpdate, StatCommit, TreeCommit};
use ysm_core::model::{SkillTreeEntry, StatBlock};
use ysm_core::random_group::RandomSkillGroup;
use ysm_core::value::{FieldKind, FieldValue};

use super::*;
use crate::SettingsStore;

#[test]
#[ignore = "reads existing effect formulas from local MariaDB without writing game data"]
fn all_live_skill_tooltip_formulas_evaluate() {
    use ysm_core::skill_tooltip::{
        FORMULA_OFFSET, SkillTooltipInput, SkillTooltipResources, TooltipMissingInput, build_skill_tooltip,
    };
    use ysm_core::value::SkillField;

    let settings = SettingsStore::at_default_location().load().unwrap().database;
    assert_eq!(settings.engine, DatabaseEngine::MariaDb);
    let mut repo = SqlRepository::new(settings).unwrap();
    let formulas = repo
        .run(async |client| {
            let rows = client
                .simple_query(
                    "SELECT [code], [value] FROM [StringResource] WHERE [code] BETWEEN 2000000000 AND 2000099999",
                )
                .await?;
            Ok(rows
                .into_iter()
                .map(|row| {
                    let mut cells = cells::Cells::new(row.values.into_iter());
                    (cells.i32(), cells.string())
                })
                .collect::<HashMap<_, _>>())
        })
        .unwrap();
    assert!(!formulas.is_empty());
    for &id in formulas.keys() {
        for (level, enhance, attack, variable) in [(1, 0, 0.0, 0.0), (5, 3, 1000.0, 1.0), (20, 10, 17250.0, 19.35)] {
            let mut fields = vec![
                SkillField {
                    name: "effect_type".into(),
                    kind: FieldKind::I32,
                    value: FieldValue::I32(id - FORMULA_OFFSET),
                },
                SkillField { name: "is_passive".into(), kind: FieldKind::Bool, value: FieldValue::Bool(true) },
            ];
            fields.extend((1..=20).map(|index| SkillField {
                name: format!("var{index}"),
                kind: FieldKind::F64,
                value: FieldValue::F64(variable * f64::from(index)),
            }));
            let record = SkillRecord { skill_id: 1, fields };
            let output = build_skill_tooltip(
                SkillTooltipInput {
                    name: "Formula test",
                    template: "#@skill_pattern_ability@#",
                    fields: &record,
                    level,
                    enhance,
                    physical_attack: attack,
                    magic_attack: attack,
                    max_mp: 2000,
                    current_mp: 1500,
                    detail: true,
                    next_level: false,
                },
                SkillTooltipResources {
                    strings: &|code| formulas.get(&code).map(String::as_str),
                    states: &|_| None,
                    item_name: None,
                    enchant_skill: None,
                    name_id: None,
                },
            );
            assert!(
                !output.missing_inputs.contains(&TooltipMissingInput::MalformedFormula(id - FORMULA_OFFSET)),
                "{id} at {level}+{enhance}"
            );
        }
    }
    println!("Evaluated {} live effect formulas in three contexts", formulas.len());
}

#[test]
#[ignore = "needs a live MariaDB database; writes are limited to connection-local temporary tables"]
fn mariadb_commit_preserves_tree_values_and_rolls_back_on_error() {
    let settings = SettingsStore::at_default_location().load().unwrap().database;
    assert_eq!(settings.engine, DatabaseEngine::MariaDb);
    let mut repo = SqlRepository::new(settings).unwrap();
    let ReadClient::MariaDb(client) =
        repo.client.insert(ReadClient::MariaDb(Box::new(connect_mariadb(&repo.settings, repo.timeouts).unwrap())))
    else {
        unreachable!();
    };

    // Every table touched by the batch is shadowed in this connection.
    for table in ["SkillTreeResource", "StatResource", "CreatureLevelBonus", "SummonRandomSkillResource"] {
        let (_, ddl): (String, String) = client.query_first(format!("SHOW CREATE TABLE {table}")).unwrap().unwrap();
        client.query_drop(ddl.replacen("CREATE TABLE ", "CREATE TEMPORARY TABLE ", 1)).unwrap();
    }
    client
        .query_drop(
            "CREATE TEMPORARY TABLE SummonResource (
            id INT, stat_id INT, skill_tree1_id INT, skill_tree2_id INT, skill_tree3_id INT,
            skill_tree4_id INT, skill_tree5_id INT, form INT
        ) ENGINE=InnoDB",
        )
        .unwrap();
    client
        .query_drop(
            "CREATE TEMPORARY TABLE SkillResource (
                id INT, icon_file_name VARCHAR(256), description TEXT NULL, payload VARBINARY(8),
                icon_length INT AS (CHAR_LENGTH(icon_file_name)) STORED
            ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
        )
        .unwrap();
    client.query_drop("INSERT INTO SummonResource VALUES (1, 20, 10, 11, 0, 0, 0, 1)").unwrap();
    client
        .query_drop("INSERT INTO SkillResource (id, icon_file_name, description, payload) VALUES (123, 'before', NULL, X'00ff')")
        .unwrap();
    client.query_drop("INSERT INTO StatResource VALUES (20, 1, 1, 1, 1, 1, 1, 1)").unwrap();

    let entry = SkillTreeEntry { skill_id: 123, jp_ratio: Decimal::new(25, 2), ..SkillTreeEntry::new_row(10, 2) };
    let tree = TreeCommit { summon_id: 1, slot: 1, original_tree_id: 10, entries: vec![entry], clone_if_shared: true };
    let skill_text = "a\\b';–";
    let mut template = repo.skill_template(123).unwrap();
    assert!(template.field("icon_length").is_none());
    template.fields.iter_mut().find(|f| f.name == "icon_file_name").unwrap().value =
        FieldValue::Text(skill_text.into());
    let insert = SkillInsert { skill_id: 9182, record: template };
    let request = CommitRequest {
        trees: vec![tree.clone()],
        skill_inserts: vec![insert.clone()],
        stats: vec![StatCommit {
            summon_id: 1,
            original_stat_id: 20,
            stats: StatBlock { id: 20, values: [4; 7] },
            clone_if_shared: true,
        }],
        level_bonuses: vec![LevelBonusUpsert { bonus_id: 1, values: [Decimal::ONE; 7] }],
        random_groups: vec![RandomSkillGroup::new(9, [123])],
        skills: vec![SkillUpdate {
            skill_id: 123,
            changes: vec![FieldChange {
                name: "icon_file_name".into(),
                kind: FieldKind::Text,
                old: FieldValue::Text("before".into()),
                new: FieldValue::Text(skill_text.into()),
            }],
        }],
        ..Default::default()
    };
    let commit = repo.commit(&request).unwrap();
    assert_eq!(
        (commit.updated_trees, commit.updated_skills, commit.updated_random_groups, commit.inserted_skills),
        (1, 1, 1, 1)
    );
    assert_eq!(repo.skill_tree_entries(12).unwrap()[0].jp_ratio, Decimal::new(25, 2));
    assert_eq!(repo.stat_scaling(1).unwrap().base_stats.values, [4; 7]);
    assert_eq!(repo.random_groups(&[9]).unwrap()[&9].slots()[0], 123);
    assert_eq!(repo.skill_record(123).unwrap().fields[1].value, FieldValue::Text(skill_text.into()));
    let created = repo.skill_record(insert.skill_id).unwrap();
    assert_eq!(created.field("description").unwrap().value, FieldValue::Null);
    assert_eq!(created.field("icon_file_name").unwrap().value, FieldValue::Text(skill_text.into()));
    assert_eq!(created.field("icon_length").unwrap().value, FieldValue::I32(6));
    assert_eq!(created.field("payload"), repo.skill_record(123).unwrap().field("payload"));

    let invalid = CommitRequest {
        trees: vec![TreeCommit { original_tree_id: 12, entries: vec![], clone_if_shared: false, ..tree.clone() }, tree],
        skill_inserts: vec![SkillInsert { skill_id: 9183, ..insert.clone() }],
        ..Default::default()
    };
    assert!(matches!(repo.commit(&invalid), Err(DataError::Query(_))));
    assert_eq!(repo.skill_tree_entries(12).unwrap().len(), 1);
    assert!(matches!(repo.skill_record(9183), Err(DataError::NotFound(_))));

    let duplicate = CommitRequest { skill_inserts: vec![insert], ..Default::default() };
    assert!(
        matches!(repo.commit(&duplicate), Err(DataError::Query(message)) if message.contains("9182 already exists"))
    );
    assert_eq!(repo.skill_record(9182).unwrap(), created);
}

#[test]
#[ignore = "copies one live template into connection-local temporary tables, leaving the database untouched"]
fn mariadb_skill_insert_round_trips_actual_skill_resource_columns() {
    let settings = SettingsStore::at_default_location().load().unwrap().database;
    assert_eq!(settings.engine, DatabaseEngine::MariaDb);
    let mut repo = SqlRepository::new(settings).unwrap();
    let ReadClient::MariaDb(client) =
        repo.client.insert(ReadClient::MariaDb(Box::new(connect_mariadb(&repo.settings, repo.timeouts).unwrap())))
    else {
        unreachable!();
    };
    const DONOR_ID: i32 = 49046;
    const NEW_ID: i32 = 99_999_989;
    let (_, ddl): (String, String) = client.query_first("SHOW CREATE TABLE SkillResource").unwrap().unwrap();
    client
        .query_drop(format!(
            "CREATE TEMPORARY TABLE ysm_skill_insert_donor AS SELECT * FROM SkillResource WHERE id = {DONOR_ID}"
        ))
        .unwrap();
    client.query_drop(ddl.replacen("CREATE TABLE ", "CREATE TEMPORARY TABLE ", 1)).unwrap();
    client.query_drop("INSERT INTO SkillResource SELECT * FROM ysm_skill_insert_donor").unwrap();

    let original = repo.skill_template(DONOR_ID).unwrap();
    assert!(original.fields.len() > 100);
    let mut request = CommitRequest {
        skill_inserts: vec![SkillInsert { skill_id: NEW_ID, record: original.clone() }],
        ..Default::default()
    };
    let effect = request.skill_inserts[0].record.fields.iter_mut().find(|field| field.name == "effect_type").unwrap();
    effect.value = FieldValue::I32(231);
    assert_eq!(repo.commit(&request).unwrap().inserted_skills, 1);
    assert_eq!(repo.skill_template(DONOR_ID).unwrap(), original);
    let created = repo.skill_template(NEW_ID).unwrap();
    let expected = &request.skill_inserts[0].record;
    for field in &created.fields {
        match field.name.as_str() {
            "id" => assert_eq!(field.value, FieldValue::I32(NEW_ID)),
            "effect_type" => assert_eq!(field.value.to_string(), "231"),
            column => assert_eq!(Some(field), expected.field(column), "column {column}"),
        }
    }
}

#[test]
#[ignore = "copies one summon into connection-local temporary tables only"]
fn mariadb_creates_standalone_variant_with_card_and_independent_trees() {
    use ysm_core::session::EditSession;
    use ysm_core::summon_creation::{SummonSkill, SummonSpec};
    let settings = SettingsStore::at_default_location().load().unwrap().database;
    assert_eq!(settings.engine, DatabaseEngine::MariaDb);
    let mut repo = SqlRepository::new(settings).unwrap();
    let donor = repo.summon_creation_context(6003).unwrap();
    let ids = donor.template.skill_tree_ids.map(|id| id.to_string()).join(", ");
    let ReadClient::MariaDb(client) = repo.client.as_mut().unwrap() else { unreachable!() };
    for (table, filter) in [
        ("ItemResource", format!("id = {}", donor.template.card_id)),
        ("StatResource", format!("id = {}", donor.template.stat_id)),
        ("StringResource", "1=0".into()),
        ("SkillTreeResource", format!("skill_tree_id IN ({ids})")),
        ("CreatureLevelBonus", "id=6003".into()),
        ("SummonResource", "id=6003".into()),
    ] {
        let (_, ddl): (String, String) = client.query_first(format!("SHOW CREATE TABLE {table}")).unwrap().unwrap();
        client
            .query_drop(format!("CREATE TEMPORARY TABLE donor_{table} AS SELECT * FROM {table} WHERE {filter}"))
            .unwrap();
        client.query_drop(ddl.replacen("CREATE TABLE ", "CREATE TEMPORARY TABLE ", 1)).unwrap();
        client.query_drop(format!("INSERT INTO {table} SELECT * FROM donor_{table}")).unwrap();
    }
    client.query_drop("CREATE TEMPORARY TABLE SkillResource (id INT PRIMARY KEY)").unwrap();
    client.query_drop("INSERT INTO SkillResource VALUES (42)").unwrap();
    // A reconnect would lose the temporary tables shadowing the live schema.
    repo.settings.server = "127.0.0.1".into();
    repo.settings.port = 1;
    let ctx = repo.summon_creation_context(6003).unwrap();
    let mut session = EditSession::new();
    let spec = SummonSpec {
        template_id: 6003,
        summon_id: ctx.next_summon_id,
        name: "Żar 'Storm'".into(),
        copy_skills: true,
        skills: vec![SummonSkill { skill_id: 42, slot: 2, level: 27, min_skill_lv: 1, max_skill_lv: 5, job_lv: 13 }],
    };
    session.stage_summon(&ctx, &spec).unwrap();
    let mut request = session.build_commit_request();
    repo.commit(&request).unwrap();
    let created = repo.summon_by_id(spec.summon_id).unwrap().unwrap();
    assert_eq!(created.summon_name, spec.name);
    assert_ne!(created.card_id, ctx.template.card_id);
    assert_ne!(created.stat_id, ctx.template.stat_id);
    assert_eq!(created.form, 1);
    assert_eq!(
        repo.stat_scaling(created.summon_id).unwrap().base_stats.values,
        repo.stat_scaling(6003).unwrap().base_stats.values
    );
    let added =
        repo.skill_tree_entries(created.skill_tree_ids[1]).unwrap().into_iter().find(|r| r.skill_id == 42).unwrap();
    assert_eq!((added.lv, added.job_lv, added.min_skill_lv, added.max_skill_lv), (27, 13, 1, 5));
    for (idx, old) in ctx.template.skill_tree_ids.into_iter().enumerate() {
        let new = created.skill_tree_ids[idx];
        if old > 0 {
            assert_ne!(old, new);
        }
        let mut copied = repo.skill_tree_entries(new).unwrap();
        copied.retain(|r| r.skill_id != 42);
        let mut original = repo.skill_tree_entries(old).unwrap();
        for row in &mut original {
            row.skill_tree_id = new;
        }
        assert_eq!(copied, original);
    }
    let ReadClient::MariaDb(client) = repo.client.as_mut().unwrap() else { unreachable!() };
    let card_target: Option<i32> =
        client.query_first(format!("SELECT summon_id FROM ItemResource WHERE id = {}", created.card_id)).unwrap();
    assert_eq!(card_target, Some(created.summon_id));
    request.string_inserts[0].code += 1;
    assert!(repo.commit(&request).is_err());
    let ReadClient::MariaDb(client) = repo.client.as_mut().unwrap() else { unreachable!() };
    let count: Option<i32> = client
        .query_first(format!("SELECT COUNT(*) FROM StringResource WHERE code = {}", request.string_inserts[0].code))
        .unwrap();
    assert_eq!(count, Some(0));
}

#[test]
#[ignore = "uses only connection-local temporary SkillResource rows on local MariaDB"]
fn mariadb_review_rechecks_inside_transaction_and_rolls_back_failed_writes() {
    let settings = SettingsStore::at_default_location().load().unwrap().database;
    assert_eq!(settings.engine, DatabaseEngine::MariaDb);
    let mut repo = SqlRepository::new(settings).unwrap();
    let mut conn = connect_mariadb(&repo.settings, repo.timeouts).unwrap();
    conn.query_drop("CREATE TEMPORARY TABLE SkillResource (id INT PRIMARY KEY, var1 INT NOT NULL) ENGINE=InnoDB")
        .unwrap();
    conn.query_drop("INSERT INTO SkillResource VALUES (23, 7)").unwrap();
    repo.client = Some(ReadClient::MariaDb(Box::new(conn)));
    let request = |old: i32, new: i32| CommitRequest {
        skills: vec![SkillUpdate {
            skill_id: 23,
            changes: vec![FieldChange {
                name: "var1".into(),
                kind: FieldKind::I32,
                old: FieldValue::I32(old),
                new: FieldValue::I32(new),
            }],
        }],
        ..Default::default()
    };
    let mut commit = |expected, new, broken| {
        repo.commit_reviewed(&mut |repo| {
            let actual = repo.skill_record(23)?;
            if actual.field("var1").unwrap().value != FieldValue::I32(expected) {
                return Err(DataError::Invalid("Stale review".into()));
            }
            let mut plan = request(expected, new);
            if broken {
                plan.skills.push(SkillUpdate {
                    skill_id: 23,
                    changes: vec![FieldChange {
                        name: "unknown_field".into(),
                        kind: FieldKind::I32,
                        old: FieldValue::Null,
                        new: FieldValue::I32(9),
                    }],
                });
            }
            Ok(plan)
        })
    };
    assert!(commit(7, 12, true).is_err());
    assert_eq!(commit(7, 11, false).unwrap().updated_skills, 1);
    assert!(commit(7, 42, false).is_err());
    assert_eq!(repo.skill_record(23).unwrap().field("var1").unwrap().value, FieldValue::I32(11));
}
