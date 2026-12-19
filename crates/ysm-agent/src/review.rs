use crate::{DraftFile, Staged};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use ysm_core::commit::CommitRequest;
use ysm_core::model::{LevelBonusUsage, RandomGroupUsage, SkillUsage, StatUsage, TreeUsage};
use ysm_core::review::build_review_rows;
use ysm_core::save_plan::{SaveAnswer, SavePlanner, SaveQuestion};
use ysm_core::session::EditSession;
use ysm_data::{SummonRepository, loader};

pub(crate) fn engine(repo: &dyn SummonRepository) -> &'static str {
    if repo.growth_model() == ysm_core::scaling::GrowthModel::Aurumis { "mariadb" } else { "sqlserver" }
}
pub(crate) fn sql(request: &CommitRequest, dialect: &str) -> Result<String, String> {
    match dialect {
        "mariadb" => Ok(ysm_core::sql_script::render_mariadb_script(request, "reviewed draft")),
        "sqlserver" => Ok(ysm_core::sql_script::render_script(request, "reviewed draft")),
        _ => Err("Choose mariadb or sqlserver.".into()),
    }
}

pub(crate) fn changes(session: &EditSession, request: &CommitRequest) -> Value {
    json!(build_review_rows(session,request).into_iter().map(|r|json!({"kind":format!("{:?}",r.kind),"category":r.category,"target":r.target,"field":r.field,"before":r.before,"after":r.after})).collect::<Vec<_>>())
}

fn details(q: &SaveQuestion) -> Value {
    match q {
        SaveQuestion::SharedTree { key, rows } => {
            json!({"kind":"shared_tree","summon_id":key.summon_id,"slot":key.slot,"tree_id":key.tree_id,"references":rows.iter().map(|TreeUsage{summon_id,summon_name,tree_slot,..}|json!([summon_id,summon_name,tree_slot])).collect::<Vec<_>>() })
        }
        SaveQuestion::SharedStat { summon_id, stat_id, rows } => {
            json!({"kind":"shared_stat","summon_id":summon_id,"stat_id":stat_id,"references":rows.iter().map(|StatUsage{summon_id,summon_name,..}|json!([summon_id,summon_name])).collect::<Vec<_>>()})
        }
        SaveQuestion::SharedRandomGroup { group_id, rows } => {
            json!({"kind":"shared_group","group_id":group_id,"references":rows.iter().map(|RandomGroupUsage{summon_id,summon_name,tree_slot,..}|json!([summon_id,summon_name,tree_slot])).collect::<Vec<_>>()})
        }
        SaveQuestion::SkillImpact { rows } => {
            json!({"kind":"skill_impact","references":rows.iter().map(|SkillUsage{skill_id,summon_id,summon_name,..}|json!([skill_id,summon_id,summon_name])).collect::<Vec<_>>()})
        }
        SaveQuestion::LevelBonusImpact { rows } => {
            json!({"kind":"level_bonus_impact","references":rows.iter().map(|LevelBonusUsage{bonus_id,summon_id,summon_name,stage_index}|json!([bonus_id,summon_id,summon_name,stage_index])).collect::<Vec<_>>()})
        }
    }
}

fn digest(v: &Value) -> String {
    format!("{:x}", Sha256::digest(v.to_string().as_bytes()))
}

pub(crate) fn plan(
    repo: &mut dyn SummonRepository,
    staged: &Staged,
    answers: &[(String, String)],
) -> Result<(Value, Option<CommitRequest>), String> {
    let session = &staged.session;
    let request = session.build_commit_request();
    if request.is_empty() {
        return Err("The draft contains no database changes to review.".into());
    }
    let trees = session.editable_tree_commits();
    let ids = trees.iter().map(|t| t.original_tree_id).collect::<Vec<_>>();
    let usage = loader::analyze_save(repo, &request, &ids).map_err(|e| e.to_string())?;
    let chain_ids = session.chain().ok_or("Select a summon.")?.summon_ids();
    let mut planner = SavePlanner::new(request, usage.clone(), chain_ids, trees, session.reserved_group_ids());
    let mut trace = Vec::new();
    let draft: &DraftFile = &staged.draft;
    let dialect = engine(repo);
    // Include complete usage (the planner displays bounded samples) and the original tree
    // contents: an identical final write could otherwise mask a different before-state.
    let seed = digest(&json!([
        repo.target_label(),
        dialect,
        draft,
        staged.before,
        staged.facts,
        changes(session, &session.build_commit_request()),
        format!("{usage:?}")
    ]));
    while let Some(q) = planner.current() {
        let mut question = details(q);
        let choices = if q.is_choice() { vec!["clone", "in_place"] } else { vec!["continue"] };
        question["options"] = json!(choices);
        let token = digest(&json!([seed, trace, question]));
        let Some((submitted, answer)) = answers.get(trace.len()) else {
            return Ok((json!({"status":"question","token":token,"question":question}), None));
        };
        if *submitted != token || !choices.contains(&answer.as_str()) {
            return Err("Review question or choice has changed. Review the draft again.".into());
        }
        let accepted = match answer.as_str() {
            "clone" => SaveAnswer::Clone,
            "in_place" => SaveAnswer::InPlace,
            "continue" => SaveAnswer::Continue,
            _ => return Err("Invalid review choice.".into()),
        };
        trace.push(json!({"question":question,"answer":answer}));
        planner.answer(accepted);
    }
    if trace.len() != answers.len() {
        return Err("Shared-resource usage changed. Review the draft again.".into());
    }
    let request = planner.finish();
    let mut trees = std::collections::BTreeMap::new();
    for tree in request.trees.iter().filter(|t| !t.clone_if_shared) {
        if trees.insert(tree.original_tree_id, &tree.entries).is_some_and(|prior| prior != &tree.entries) {
            return Err(format!(
                "Two staged slots would write different rows to tree {}. Revise the draft or choose a clone.",
                tree.original_tree_id
            ));
        }
    }
    let mut stats = std::collections::BTreeMap::new();
    for stat in request.stats.iter().filter(|s| !s.clone_if_shared) {
        if stats.insert(stat.original_stat_id, stat.stats.values).is_some_and(|prior| prior != stat.stats.values) {
            return Err(format!(
                "Two staged summons would overwrite stat row {} with different values.",
                stat.original_stat_id
            ));
        }
    }
    let rows = changes(session, &request);
    let token = digest(&json!([seed, trace, sql(&request, dialect)?, rows]));
    Ok((
        json!({"status":"ready","token":token,"target":repo.target_label(),"dialect":dialect,"decisions":trace,"changes":rows,"assertions":staged.assertions,"draft":draft}),
        Some(request),
    ))
}
