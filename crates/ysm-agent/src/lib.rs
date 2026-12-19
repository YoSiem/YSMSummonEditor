//! Shared headless workspace for editor research, draft review and transactional saves.
pub mod art;
pub mod context;
mod draft;
pub mod readback;
pub mod research;
mod review;
pub mod selection;
pub use draft::{DraftFile, load_draft};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use ysm_core::assistant::{self, Inputs, verification};
use ysm_core::session::{EditSession, TreeRef};
use ysm_data::{DataError, SummonRepository, loader};

const ASSERTION_GUIDE: &str = r#"First call preview_proposal with assertions omitted and inspect its facts object. Each assertion has exactly two keys: {"path":"/stats/1013/base/str","equals":48}. Paths begin with / and are relative to facts, not to the response root. The stat sum is /stats/1013/total (beside base). Other paths include /skills/<id>/fields/delay_cooltime, /groups/<id>, /rows/0/max_skill_lv, /summons/<id>/name and /icon/sha256. Use the IDs and array positions returned for the current draft. Reissue the same draft with the expected values from the user's brief."#;

pub struct AgentWorkspace {
    repo: Box<dyn SummonRepository>,
    open: Option<Open>,
    staged: Option<Staged>,
    answers: Vec<(String, String)>,
}
struct Open {
    session: EditSession,
    tree: TreeRef,
    inputs: Inputs,
}
struct Staged {
    session: EditSession,
    tree: TreeRef,
    inputs: Inputs,
    draft: DraftFile,
    before: Value,
    facts: Value,
    assertions: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    summon_id: i32,
    stage: Option<u8>,
    slot: Option<u8>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    draft: DraftFile,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IconRequest {
    draft: Option<DraftFile>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    token: String,
    answer: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    token: String,
    dialect: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Commit {
    token: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
fn args<T: DeserializeOwned>(v: &Value) -> Result<T, String> {
    serde_json::from_value(v.clone()).map_err(|e| e.to_string())
}

/// Observed private-session resources and the digest of any rendered, uninstalled client artwork.
pub fn draft_facts(
    session: &EditSession,
    tree: TreeRef,
    inputs: &Inputs,
    ops: &[Value],
    icon: Option<&Value>,
) -> Result<Value, String> {
    use sha2::{Digest, Sha256};
    let mut facts = verification::facts(session, tree, inputs, ops);
    if let Some(icon) = icon {
        let art: art::Icon = serde_json::from_value(icon.clone()).map_err(|e| e.to_string())?;
        let png = art.png()?;
        facts["icon"] = json!({"name":art.name,"width":64,"height":64,"sha256":format!("{:x}",Sha256::digest(&png))});
    }
    Ok(facts)
}

fn load_session(repo: &mut dyn SummonRepository, target: &Target) -> Result<(EditSession, TreeRef), String> {
    let s = repo
        .summon_by_id(target.summon_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Unknown summon {}.", target.summon_id))?;
    let bundle = loader::load_chain(repo, &s).map_err(|e| e.to_string())?;
    let stage = (1..=3)
        .find(|stage| bundle.chain.stage(*stage).is_some_and(|r| r.summon_id == s.summon_id))
        .ok_or("Summon is absent from its evolution chain.")?;
    if target.stage.is_some_and(|n| n != stage) {
        return Err(format!("Summon {} occupies stage {stage} of this chain. Use its actual form ID.", s.summon_id));
    }
    let slot = target.slot.unwrap_or(1);
    if !(1..=5).contains(&slot) {
        return Err("Use a tree slot from 1 through 5.".into());
    }
    let tree = TreeRef::new(stage, slot);
    let mut session = EditSession::new();
    session.load(bundle);
    Ok((session, tree))
}

fn open_target(repo: &mut dyn SummonRepository, target: &Target) -> Result<Open, String> {
    let (session, tree) = load_session(repo, target)?;
    let aurumis = repo.growth_model() == ysm_core::scaling::GrowthModel::Aurumis;
    let inputs = context::ContextRequest::new(&session, tree, None, aurumis, "")
        .ok_or("Missing selected form.")?
        .load(repo)
        .map_err(|e| e.to_string())?;
    Ok(Open { session, tree, inputs })
}

fn draft_target(d: &DraftFile) -> Target {
    Target { summon_id: d.summon_id, stage: Some(d.stage), slot: Some(d.slot) }
}

fn prepare(repo: &mut dyn SummonRepository, base: &EditSession, draft: &DraftFile) -> Result<Staged, String> {
    let tree = draft.tree();
    let mut session = base.clone();
    let ops = draft.resolved_operations(&session)?;
    let inputs = load_draft(&session, tree, draft, repo)?;
    let trees = session
        .stages()
        .iter()
        .flat_map(|s| &s.trees)
        .filter(|t| t.is_editable())
        .map(|t| {
            json!([t.summon_id, t.tree.slot, t.tree_id, t.original.iter().map(draft::row_key).collect::<Vec<_>>()])
        })
        .collect::<Vec<_>>();
    assistant::apply(&mut session, tree, &inputs, &json!(&ops))?;
    let facts = draft_facts(&session, tree, &inputs, &ops, draft.icon.as_ref())?;
    let checked = verification::check(&facts, &draft.assertions)?;
    if checked.iter().any(|a| !a.passed) {
        return Err(format!("Draft assertions failed: {}. {ASSERTION_GUIDE}", json!(checked)));
    }
    Ok(Staged { session, tree, inputs, draft: draft.clone(), before: json!(trees), facts, assertions: json!(checked) })
}

impl AgentWorkspace {
    pub fn new(repo: Box<dyn SummonRepository>) -> Self {
        Self { repo, open: None, staged: None, answers: Vec::new() }
    }

    pub fn call(&mut self, name: &str, arguments: &Value) -> Result<Value, String> {
        match name {
            "select_target" => {
                if self.staged.is_some() {
                    return Err("Discard or commit the staged draft before switching targets.".into());
                }
                let open = open_target(self.repo.as_mut(), &args(arguments)?)?;
                let overview = selection::overview(&assistant::context(&open.session, open.tree, &open.inputs));
                self.open = Some(open);
                self.answers.clear();
                Ok(overview)
            }
            "inspect_selection" => {
                let (session, tree, inputs) = self.current()?;
                selection::read(&assistant::context(session, tree, inputs), arguments)
            }
            "preview_proposal" | "stage_proposal" => {
                let Proposal { draft } = args(arguments)?;
                draft.validate()?;
                let same_target = self.open.as_ref().is_some_and(|o| {
                    o.tree == draft.tree()
                        && o.session
                            .chain()
                            .and_then(|c| c.stage(o.tree.stage))
                            .is_some_and(|s| s.summon_id == draft.summon_id)
                });
                if !same_target && self.staged.is_some() {
                    return Err("A draft for another target is staged. Commit or discard it first.".into());
                }
                let fresh =
                    if same_target { None } else { Some(open_target(self.repo.as_mut(), &draft_target(&draft))?) };
                let open = fresh.as_ref().or(self.open.as_ref()).ok_or("No selected form.")?;
                // Only a caller in the inspected session may supply its local row UIDs. A file
                // opened on a new target needs portable row selectors from a previous export.
                if !same_target {
                    draft.resolved_operations(&open.session)?;
                }
                let bound = draft.bound(&open.session)?;
                let staged = prepare(self.repo.as_mut(), &open.session, &bound)?;
                let request = staged.session.build_commit_request();
                let out = json!({"status":if name=="preview_proposal"{"preview"}else{"staged"},"changes":review::changes(&staged.session,&request),"facts":staged.facts,"assertions":staged.assertions,"draft":staged.draft,"operation_schema":1});
                if name == "stage_proposal" {
                    if let Some(open) = fresh {
                        self.open = Some(open);
                    }
                    self.staged = Some(staged);
                    self.answers.clear();
                }
                Ok(out)
            }
            "review_changes" => {
                let _: Empty = args(arguments)?;
                let (view, _) = self.plan()?;
                Ok(view)
            }
            "answer_review" => {
                let Answer { token, answer } = args(arguments)?;
                let mut answers = self.answers.clone();
                answers.push((token, answer));
                let staged = self.staged.as_ref().ok_or("No staged draft.")?;
                let (view, _) = review::plan(self.repo.as_mut(), staged, &answers)?;
                self.answers = answers;
                Ok(view)
            }
            "export_sql" => {
                let Export { token, dialect } = args(arguments)?;
                let (view, request) = self.plan()?;
                ready(&view, request, &token)?;
                let draft = &self.staged.as_ref().ok_or("No staged draft.")?.draft;
                let request = recheck(self.repo.as_mut(), draft, &self.answers, &token)?;
                let dialect = dialect.as_deref().unwrap_or_else(|| review::engine(self.repo.as_ref()));
                Ok(json!({"sql":review::sql(&request,dialect)?,"dialect":dialect,"token":token}))
            }
            "commit_changes" => self.commit(args(arguments)?),
            "export_icon" => {
                use base64::Engine;
                let IconRequest { draft } = args(arguments)?;
                let source = draft
                    .as_ref()
                    .or_else(|| self.staged.as_ref().map(|s| &s.draft))
                    .ok_or("Supply a draft or stage one first.")?;
                let (name, bytes) = source.icon_png()?;
                Ok(
                    json!({"name":name,"mime_type":"image/png","png_base64":base64::engine::general_purpose::STANDARD.encode(bytes)}),
                )
            }
            "discard_changes" => {
                let _: Empty = args(arguments)?;
                self.answers.clear();
                self.staged = None;
                Ok(json!({"status":"discarded"}))
            }
            "describe_operation" => assistant::operation_help(arguments),
            "workspace_info" => {
                let _: Empty = args(arguments)?;
                Ok(
                    json!({"target":self.repo.target_label(),"dialect":review::engine(self.repo.as_ref()),"draft_version":1,"operation_instructions":assistant::INSTRUCTIONS,"operation_schema":assistant::operation_schema(),"assertion_instructions":ASSERTION_GUIDE,"has_staged_draft":self.staged.is_some()}),
                )
            }
            _ => {
                let selected =
                    self.open.as_ref().and_then(|o| o.session.chain()?.stage(o.tree.stage)).map_or(0, |s| s.summon_id);
                let result = research::run(self.repo.as_mut(), name, arguments, selected).map_err(|e| e.to_string())?;
                if let Some(open) = self.open.as_mut() {
                    open.inputs.records.extend(result.records);
                    open.inputs.displays.extend(result.displays);
                    open.inputs.states.extend(result.states);
                }
                Ok(result.data)
            }
        }
    }
    fn current(&self) -> Result<(&EditSession, TreeRef, &Inputs), String> {
        if let Some(s) = &self.staged {
            return Ok((&s.session, s.tree, &s.inputs));
        }
        self.open.as_ref().map(|s| (&s.session, s.tree, &s.inputs)).ok_or_else(|| "Select a summon first.".into())
    }
    fn plan(&mut self) -> Result<(Value, Option<ysm_core::commit::CommitRequest>), String> {
        review::plan(self.repo.as_mut(), self.staged.as_ref().ok_or("No staged draft.")?, &self.answers)
    }
    fn commit(&mut self, request: Commit) -> Result<Value, String> {
        let (view, planned) = self.plan()?;
        let reviewed = ready(&view, planned, &request.token)?;
        let staged = self.staged.as_ref().ok_or("No staged draft.")?;
        let draft = staged.draft.clone();
        let answers = self.answers.clone();
        let commit = self
            .repo
            .commit_reviewed(&mut |repo| recheck(repo, &draft, &answers, &request.token).map_err(DataError::Invalid));
        let committed = match commit {
            Ok(receipt) => receipt,
            Err(error) if error.is_connection_problem() => {
                self.open = None;
                self.staged = None;
                self.answers.clear();
                return Err(format!(
                    "Commit outcome is unknown after a connection failure: {error}. Inspect the database before retrying."
                ));
            }
            Err(error) => return Err(error.to_string()),
        };
        self.answers.clear();
        self.open = None;
        let verification = readback::verify(self.repo.as_mut(), &reviewed, &readback::Expected::from_stage(staged));
        self.staged = None;
        let verified = verification.verified();
        let reload = match open_target(self.repo.as_mut(), &draft_target(&draft)) {
            Ok(open) => {
                self.open = Some(open);
                Value::Null
            }
            Err(e) => json!(e),
        };
        Ok(
            json!({"status":"committed","token":request.token,"counts":readback::counts(committed),"verified":verified,"verification_scope":"database","verification":verification,"reload_error":reload,
                "client_icon":draft.icon.as_ref().map(|i|json!({"name":i["name"],"status":"requires_client_export","next":"Export the draft icon as PNG and install it in your client assets."}))}),
        )
    }
}
fn recheck(
    repo: &mut dyn SummonRepository,
    draft: &DraftFile,
    answers: &[(String, String)],
    token: &str,
) -> Result<ysm_core::commit::CommitRequest, String> {
    let (session, _tree) = load_session(repo, &draft_target(draft))?;
    let fresh = prepare(repo, &session, draft)?;
    let (view, plan) = review::plan(repo, &fresh, answers)?;
    ready(&view, plan, token)
}
fn ready(
    view: &Value,
    req: Option<ysm_core::commit::CommitRequest>,
    token: &str,
) -> Result<ysm_core::commit::CommitRequest, String> {
    if view["status"] != "ready" {
        return Err("Resolve shared-resource questions before export or commit.".into());
    }
    if view["token"].as_str() != Some(token) {
        return Err("Review token is stale or does not match this target and draft.".into());
    }
    req.ok_or_else(|| "Missing reviewed request.".into())
}
pub fn specs() -> Vec<Value> {
    let mut tools = research::specs();
    tools.push(selection::spec());
    tools.push(assistant::operation_help_tool());
    let token = json!({"type":"string","description":"Exact token returned by review."});
    let draft = json!({"type":"object","description":"Version 1 complete draft. Get supported operation shapes from workspace_info.","properties":{
        "version":{"type":"integer","enum":[1]},"summon_id":{"type":"integer"},"stage":{"type":"integer"},"slot":{"type":"integer"},"title":{"type":"string"},
        "operations":{"type":"array","items":{"type":"object"}},"assertions":{"type":"array","maxItems":64,"description":ASSERTION_GUIDE,"items":{"type":"object","required":["path","equals"],"properties":{"path":{"type":"string","pattern":"^/","description":"JSON Pointer into returned facts."},"equals":{"description":"Expected JSON value including its type."}},"additionalProperties":false}},"icon":{"type":["object","null"]}
    },"additionalProperties":false,"required":["version","summon_id","stage","slot","title","operations"]});
    for (name, description, properties, required) in [
        (
            "workspace_info",
            "Show database target, dialect, draft schema and available edit operations.",
            json!({}),
            vec![],
        ),
        (
            "select_target",
            "Load an exact summon form and tree; the stage must agree with the summon ID.",
            json!({"summon_id":{"type":"integer"},"stage":{"type":"integer"},"slot":{"type":"integer"}}),
            vec!["summon_id"],
        ),
        (
            "preview_proposal",
            "Validate and materialize a complete draft on a private copy, including before/after values and assertions.",
            json!({"draft":draft}),
            vec!["draft"],
        ),
        (
            "stage_proposal",
            "Stage a complete draft for review, replacing an earlier draft of the same target. Returns a portable, bound draft.",
            json!({"draft":draft}),
            vec!["draft"],
        ),
        (
            "review_changes",
            "Check shared database resources and return the next decision or final review token.",
            json!({}),
            vec![],
        ),
        (
            "answer_review",
            "Resolve the current shared-resource question using its token and displayed options.",
            json!({"token":token,"answer":{"type":"string","enum":["clone","in_place","continue"]}}),
            vec!["token", "answer"],
        ),
        (
            "export_sql",
            "Render the reviewed transaction as SQL. The configured database dialect is the default.",
            json!({"token":token,"dialect":{"type":"string","enum":["mariadb","sqlserver"]}}),
            vec!["token"],
        ),
        (
            "commit_changes",
            "Commit the exact reviewed transaction after rechecking sources and sharing under lock; reopen and verify persisted rows.",
            json!({"token":token}),
            vec!["token"],
        ),
        (
            "export_icon",
            "Render a draft's client icon as a 64×64 PNG. Returns base64 bytes and a safe filename; it does not write files.",
            json!({"draft":draft}),
            vec![],
        ),
        ("discard_changes", "Discard the private staged draft and its review decisions.", json!({}), vec![]),
    ] {
        tools.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}}));
    }
    tools
}

#[cfg(test)]
mod tests;
