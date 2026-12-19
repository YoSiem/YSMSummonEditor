//! Optional verification against local SQL Server using only session-local tables.

use std::io::Write;
use std::process::Command;

use ysm_core::commit::{CommitRequest, SkillInsert};
use ysm_core::sql_script::render_script;
use ysm_core::value::{FieldKind, FieldValue, SkillField, SkillRecord};

#[test]
#[ignore = "needs local SQL Server and sqlcmd with Windows authentication"]
fn new_skill_script_preserves_fields_rejects_duplicates_and_rolls_back() {
    let insert = SkillInsert {
        skill_id: 20,
        record: SkillRecord {
            skill_id: 10,
            fields: vec![
                SkillField {
                    name: "name".into(), kind: FieldKind::Text, value: FieldValue::Text("żółć ' \\".into())
                },
                SkillField { name: "optional".into(), kind: FieldKind::I32, value: FieldValue::Null },
                SkillField { name: "payload".into(), kind: FieldKind::Unsupported, value: FieldValue::Null },
                SkillField { name: "amount".into(), kind: FieldKind::F64, value: FieldValue::F64(1e100) },
            ],
        },
    };
    let script = |skill_inserts| {
        render_script(&CommitRequest { skill_inserts, ..Default::default() }, "test")
            .replace("[SkillResource]", "#SkillResource")
    };
    let create = script(vec![insert.clone()]);
    let duplicate = script(vec![SkillInsert { skill_id: 30, ..insert.clone() }, insert]);
    let batch = format!(
        "SET NOCOUNT ON;
         CREATE TABLE #SkillResource (
             id INT, name NVARCHAR(80), optional INT NULL, payload VARBINARY(8), amount FLOAT, name_length AS LEN(name)
         );
         INSERT INTO #SkillResource (id, name, optional, payload) VALUES (10, N'Template', 1, 0x00FF);
         {create}
         IF NOT EXISTS (SELECT 1 FROM #SkillResource WHERE id = 20 AND name = N'żółć '' \\'
                         AND optional IS NULL AND payload = 0x00FF AND name_length = 8 AND amount = 1e100)
             THROW 50003, 'Skill fields failed to round-trip', 1;
         BEGIN TRY
             {duplicate}
             THROW 50004, 'Save unexpectedly accepted a duplicate', 1;
         END TRY
         BEGIN CATCH
             IF @@TRANCOUNT <> 0 ROLLBACK TRANSACTION;
             IF ERROR_NUMBER() <> 50001 THROW;
         END CATCH;
         IF EXISTS (SELECT 1 FROM #SkillResource WHERE id = 30)
             THROW 50005, 'Failed to roll back the new row', 1;
         IF (SELECT COUNT(*) FROM #SkillResource WHERE id = 20) <> 1
             THROW 50006, 'Duplicate changed the first row', 1;
         IF NOT EXISTS (SELECT 1 FROM #SkillResource WHERE id = 10 AND name = N'Template' AND optional = 1)
             THROW 50007, 'Template changed when saving its copy', 1;
         SELECT 'verified';
         GO\n"
    );
    verify_with_sqlcmd("skill", &batch);
}

fn verify_with_sqlcmd(case: &str, batch: &str) {
    let input = std::env::temp_dir().join(format!("ysm-{case}-insert-{}.sql", std::process::id()));
    let mut file = std::fs::File::create_new(&input).unwrap();
    file.write_all(batch.as_bytes()).unwrap();
    drop(file);
    // sqlcmd applies the input code page to files. Piped input uses the console code page.
    let output = Command::new("sqlcmd")
        .args(["-S", "localhost", "-d", "tempdb", "-E", "-C", "-b", "-f", "65001"])
        .arg("-i")
        .arg(&input)
        .output();
    std::fs::remove_file(input).unwrap();
    let output = output.unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    assert!(stdout.contains("verified"));
}

#[test]
#[ignore = "needs local SQL Server; all writes use session-local temporary tables"]
fn new_summon_script_copies_independent_resources_atomically() {
    use ysm_core::session::EditSession;
    use ysm_core::summon_creation::{SummonSkill, SummonSpec};
    use ysm_data::{InMemoryRepository, SummonRepository};
    let mut ctx = InMemoryRepository::demo().summon_creation_context(1203).unwrap();
    ctx.columns.tree = "skill_tree_id skill_id skill_group_id min_skill_lv max_skill_lv lv job_lv need_skill_id_1 need_skill_lv_1 need_skill_id_2 need_skill_lv_2 need_skill_id_3 need_skill_lv_3 cenhance_min cenhance_max".split_whitespace().map(str::to_string).collect();
    let mut session = EditSession::new();
    let spec = SummonSpec {
        template_id: 1203,
        summon_id: ctx.next_summon_id,
        name: "Żar 'Storm'".into(),
        copy_skills: true,
        skills: vec![SummonSkill { skill_id: 42, slot: 2, level: 27, min_skill_lv: 2, max_skill_lv: 5, job_lv: 13 }],
    };
    session.stage_summon(&ctx, &spec).unwrap();
    let mut request = session.build_commit_request();
    request.trees.push(ysm_core::commit::TreeCommit {
        summon_id: 1203,
        slot: 1,
        original_tree_id: ctx.template.skill_tree_ids[0],
        entries: Vec::new(),
        clone_if_shared: true,
    });
    let insert = request.summon_inserts[0].clone();
    fn temp_resource_script(request: &CommitRequest) -> String {
        let mut sql = render_script(request, "test");
        for table in [
            "SkillTreeResource",
            "SkillResource",
            "SummonResource",
            "StatResource",
            "ItemResource",
            "StringResource",
            "CreatureLevelBonus",
        ] {
            sql = sql.replace(table, &format!("#{table}"));
        }
        sql
    }
    let create = temp_resource_script(&request);
    request.string_inserts[0].code += 1;
    let duplicate = temp_resource_script(&request);
    let columns = ctx.columns.tree.iter().map(|c| format!("[{c}] INT")).collect::<Vec<_>>().join(", ");
    let tree_ids = ctx.template.skill_tree_ids.map(|v| v.to_string()).join(", ");
    let stats = "[str] INT,[vit] INT,[dex] INT,[agi] INT,[int] INT,[men] INT,[luk] INT";
    let batch = format!(
      "SET NOCOUNT ON;
       CREATE TABLE #StringResource (name NVARCHAR(64), group_id INT, code INT, value NVARCHAR(3072));
       CREATE TABLE #SkillResource (id INT);
       CREATE TABLE #SummonResource (id INT,name_id INT,form INT,evolve_target INT,card_id INT, stat_id INT,
            skill_tree1_id INT,skill_tree2_id INT,skill_tree3_id INT,skill_tree4_id INT,skill_tree5_id INT);
       CREATE TABLE #ItemResource (id INT, name_id INT, summon_id INT);
       CREATE TABLE #StatResource (id INT,{stats});
       CREATE TABLE #CreatureLevelBonus (id INT,{stats});
       CREATE TABLE #SkillTreeResource ({columns});
       INSERT INTO #SkillResource VALUES (42);
       INSERT INTO #SummonResource VALUES (1203, 1, 3, 0, {old_card},{old_stat},{tree_ids});
       INSERT INTO #ItemResource VALUES ({old_card},1,1201);
       INSERT INTO #StatResource VALUES ({old_stat},1,2,3,4,5,6,7);
       INSERT INTO #CreatureLevelBonus VALUES (1203,1,2,3,4,5,6,7);
       INSERT INTO #SkillTreeResource VALUES ({old_tree},9,0,1,1,4,1,0,0,0,0,0,0,0,0);
       {create}
       GO
       IF NOT EXISTS (SELECT 1 FROM #SummonResource WHERE id={new} AND form=1 AND card_id={card} AND stat_id={stat} AND skill_tree1_id={tree})
         THROW 50002, 'Missing standalone summon', 1;
       IF NOT EXISTS (SELECT 1 FROM #ItemResource WHERE id={card} AND summon_id={new})
         THROW 50003, 'Card points at the wrong summon', 1;
       IF NOT EXISTS (SELECT 1 FROM #SkillTreeResource WHERE skill_tree_id={tree} AND skill_id=9)
         THROW 50004, 'Template tree was not copied', 1;
       IF NOT EXISTS (SELECT 1 FROM #SkillTreeResource WHERE skill_tree_id={added_tree} AND skill_id=42 AND lv=27 AND job_lv=13 AND min_skill_lv=2 AND max_skill_lv=5)
         THROW 50005, 'Missing added skill', 1;
       IF NOT EXISTS (SELECT 1 FROM #StringResource WHERE code={code} AND value=N'Żar ''Storm''')
         THROW 50006, 'Incorrect summon name', 1;
       BEGIN TRY
         {duplicate}
         THROW 50007, 'Duplicate accepted', 1;
       END TRY
       BEGIN CATCH
         IF @@TRANCOUNT <> 0 ROLLBACK TRANSACTION;
         IF ERROR_NUMBER() <> 50001 THROW;
       END CATCH;
       IF EXISTS (SELECT 1 FROM #StringResource WHERE code={duplicate_code})
         THROW 50008, 'Partial write after failure', 1;
       SELECT 'verified';
       GO\n",
        old_card = ctx.template.card_id,
        old_stat = ctx.template.stat_id,
        old_tree = ctx.template.skill_tree_ids[0],
        new = spec.summon_id,
        card = insert.card_id,
        stat = insert.stat_id,
        tree = insert.tree_ids[0],
        added_tree = insert.tree_ids[1],
        code = insert.name_code,
        duplicate_code = request.string_inserts[0].code,
    );
    verify_with_sqlcmd("summon", &batch);
}
