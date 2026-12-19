//! A task keeps its plan, working draft and checked outcomes across model turns.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Design, DesignTools, Update, record_usage, transport};
use crate::state::AppState;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ysm_agent::DraftFile;
use ysm_core::assistant::{
    self as domain,
    verification::{self, Assertion, CheckResult},
};
use ysm_core::session::TreeRef;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) struct Scope {
    source: String,
    pub summon_id: i32,
    pub stage: u8,
    pub slot: u8,
}
impl Scope {
    pub fn from_state(state: &AppState) -> Option<Self> {
        let tree = state.active_tree_ref();
        let summon_id = state.session.chain()?.stage(tree.stage)?.summon_id;
        let db = &state.settings.database;
        let source = if state.demo { "demo".into() } else { format!("{} {}", db.engine.label(), db.display_target()) };
        Some(Self { source, summon_id, stage: tree.stage, slot: tree.slot })
    }
    fn folder(&self) -> PathBuf {
        use sha2::{Digest, Sha256};
        // A stable key keeps the journal discoverable across Rust and editor upgrades.
        let mut hash = Sha256::new();
        hash.update(b"ysm/task-scope/v1");
        hash.update(self.source.as_bytes());
        hash.update(self.summon_id.to_be_bytes());
        hash.update([self.stage, self.slot]);
        ysm_data::SettingsStore::at_default_location()
            .path()
            .with_file_name("agent-tasks")
            .join(format!("{:x}", hash.finalize()))
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub(super) struct RunReport {
    #[serde(skip)]
    pub reference: Option<(Scope, String)>,
    pub goal: String,
    pub status: String,
    pub steps: Vec<String>,
    pub events: Vec<String>,
    pub checks: Vec<CheckResult>,
    pub revision: u32,
}
#[derive(Serialize, Deserialize)]
struct Checkpoint {
    version: u8,
    scope: Scope,
    report: RunReport,
    kind: Option<String>,
    draft: Option<DraftFile>,
    baseline: Option<Value>,
    #[serde(default)]
    stamp: Option<String>,
    #[serde(default)]
    followups: Vec<String>,
    assertions: Vec<Assertion>,
}

pub(super) fn draft_file(
    design: &Design,
    scope: &Scope,
    session: &ysm_core::session::EditSession,
) -> Result<DraftFile, String> {
    DraftFile {
        version: 1,
        summon_id: scope.summon_id,
        stage: scope.stage,
        slot: scope.slot,
        title: design.title.clone(),
        operations: design.operations.clone(),
        icon: design.icon.as_ref().map(|icon| json!(icon)),
        assertions: design.assertions.clone(),
    }
    .bound(session)
}

fn write_checkpoint(path: &Path, checkpoint: &Checkpoint) -> Result<(), String> {
    let mut f = tempfile::NamedTempFile::new_in(path.parent().ok_or("Missing checkpoint directory.")?)
        .map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut f, checkpoint).map_err(|e| e.to_string())?;
    f.flush().and_then(|_| f.as_file().sync_all()).map_err(|e| e.to_string())?;
    f.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}

fn open_journal(
    dir: &Path,
    scope: &Scope,
    goal: &str,
    resume: bool,
    exact: Option<&str>,
) -> Result<(PathBuf, Checkpoint), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    if resume {
        let mut candidates = std::fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .filter(|e| {
                e.path().extension().is_some_and(|ext| ext == "json")
                    && e.file_name().to_string_lossy().starts_with("task-")
                    && exact.is_none_or(|file| e.file_name() == std::ffi::OsStr::new(file))
            })
            .collect::<Vec<_>>();
        candidates.sort_by_cached_key(|e| std::cmp::Reverse(e.metadata().and_then(|m| m.modified()).ok()));
        for entry in &candidates {
            let Ok(file) = std::fs::File::open(entry.path()) else {
                continue;
            };
            if file.metadata().map_err(|e| e.to_string())?.len() > 8 * 1024 * 1024 {
                continue;
            }
            if let Ok(saved) = serde_json::from_reader::<_, Checkpoint>(file.take(8 * 1024 * 1024))
                && saved.version == 1
                && &saved.scope == scope
            {
                return Ok((entry.path(), saved));
            }
        }
        return Err(if candidates.is_empty() {
            "No saved task for this database, form and tree."
        } else {
            "The available task checkpoints could not be read for this target."
        }
        .into());
    }
    let saved = Checkpoint {
        version: 1,
        scope: scope.clone(),
        report: RunReport { goal: goal.to_owned(), status: "Starting".into(), ..Default::default() },
        kind: None,
        draft: None,
        baseline: None,
        assertions: vec![],
        stamp: None,
        followups: vec![],
    };
    let mut file =
        tempfile::Builder::new().prefix("task-").suffix(".pending").tempfile_in(dir).map_err(|e| e.to_string())?;
    let path = file.path().with_extension("json");
    serde_json::to_writer(&mut file, &saved).map_err(|e| e.to_string())?;
    file.flush().and_then(|_| file.as_file().sync_all()).map_err(|e| e.to_string())?;
    file.persist_noclobber(&path).map_err(|e| e.error.to_string())?;
    Ok((path, saved))
}

fn tool(name: &str, desc: &str, properties: Value, required: &[&str]) -> Value {
    json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
}
pub(super) fn specs() -> Vec<Value> {
    vec![
        tool(
            "plan_task",
            "Agent mode: set the ordered plan, choosing edit or research according to the user's goal.",
            json!({"kind":{"type":"string","enum":["edit","research"]},"steps":{"type":"array","minItems":1,"maxItems":8,"items":{"type":"string"}}}),
            &["kind", "steps"],
        ),
        tool(
            "edit_draft",
            "Agent mode: append a batch to the current private draft, or atomically replace it. Failed edits preserve the previous revision. inspect_selection then sees the resulting state. An omitted icon is kept on append.",
            json!({"mode":{"type":"string","enum":["append","replace"]},"expected_revision":{"type":"integer","minimum":0,"description":"Revision this edit was prepared against; stale edits are rejected."},"title":{"type":"string"},"operations":{"type":"array","items":{"type":"object","additionalProperties":true}},"icon":{"type":["object","null"],"additionalProperties":true}}),
            &["mode", "title", "operations"],
        ),
        tool(
            "inspect_result",
            "Agent mode: inspect concrete resulting facts, optionally at a JSON Pointer such as /stats or /groups. Skill fields use their actual column names. Use these paths for tests.",
            json!({"path":{"type":"string"}}),
            &[],
        ),
        tool(
            "verify_draft",
            "Agent mode: check concrete expected values against the current revision. Test each deliverable from the user brief (not merely the operation count). Any further edit invalidates the checks.",
            json!({"assertions":{"type":"array","minItems":1,"maxItems":64,"items":{"type":"object","properties":{"path":{"type":"string"},"equals":{}},"required":["path","equals"],"additionalProperties":false}}}),
            &["assertions"],
        ),
        tool(
            "finish_task",
            "Agent mode: submit the verified edit for human review, or conclude an evidence-backed research task.",
            json!({"summary":{"type":"string"}}),
            &["summary"],
        ),
        tool(
            "ask_for_decision",
            "Agent mode: pause a task only when a missing user decision blocks meaningful progress. The task and draft are checkpointed.",
            json!({"question":{"type":"string"}}),
            &["question"],
        ),
    ]
}

struct Run<'a, 'b> {
    tools: &'a mut DesignTools<'b>,
    path: PathBuf,
    saved: Checkpoint,
    observed: Value,
    verified: Option<u32>,
    reads: usize,
    terminal: bool,
    paused: bool,
    progress: u32,
}
impl Run<'_, '_> {
    fn publish(&self) {
        let _ = self.tools.updates.send(Update::Run(self.saved.report.clone()));
    }
    fn event(&mut self, label: String) {
        if self.saved.report.events.len() == 48 {
            self.saved.report.events.remove(0);
        }
        self.saved.report.events.push(label);
        self.progress = self.progress.saturating_add(1);
        self.publish();
    }
    fn save(&self) -> Result<(), String> {
        write_checkpoint(&self.path, &self.saved)
    }
    fn materialize(&mut self, mut design: Design, restoring: bool) -> Result<Value, String> {
        use sha2::{Digest, Sha256};
        design.assertions.clear();
        let bound = draft_file(&design, &self.saved.scope, self.tools.session)?;
        let mut applied = self.tools.session.clone();
        domain::apply(&mut applied, self.tools.tree, self.tools.inputs, &json!(design.operations))?;
        let observed = ysm_agent::draft_facts(
            &applied,
            self.tools.tree,
            self.tools.inputs,
            &design.operations,
            bound.icon.as_ref(),
        )?;
        let baseline = verification::facts(self.tools.session, self.tools.tree, self.tools.inputs, &design.operations);
        let mut digest = Sha256::new();
        digest.update(ysm_core::sql_script::render_script(&applied.build_commit_request(), "task-checkpoint-v1"));
        digest.update(observed.to_string());
        let stamp = format!("{:x}", digest.finalize());
        if restoring && (self.saved.baseline.as_ref() != Some(&baseline) || self.saved.stamp.as_ref() != Some(&stamp)) {
            return Err("The game records or inherited donor values differ from the checkpoint. Start a fresh task to rebase the design.".into());
        }
        self.tools.call("preview_changes", &json!(design))?;
        self.observed = observed;
        self.tools.snapshot = domain::context(&applied, self.tools.tree, self.tools.inputs);
        if !restoring {
            self.saved.baseline = Some(baseline);
            self.saved.stamp = Some(stamp);
            self.saved.draft = Some(bound);
            self.saved.report.revision += 1;
            self.saved.report.checks.clear();
            self.saved.assertions.clear();
            self.verified = None;
            self.event(format!("Revision {} · {} operations", self.saved.report.revision, design.operations.len()));
            self.save()?;
        }
        let facts = if self.observed.to_string().len() < 16_000 {
            self.observed.clone()
        } else {
            json!({"detail":"Use inspect_result with /stats/<id>, /skills/<id>/fields/<column>, /rows, /groups/<id> or /summons/<id>."})
        };
        Ok(
            json!({"revision":self.saved.report.revision,"operations":design.operations.len(),"facts":facts,"live_session_changed":false}),
        )
    }
    fn call(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        if self.terminal {
            return Err("This task is finished or awaiting a decision.".into());
        }
        match name {
            "plan_task" => {
                let kind = args["kind"]
                    .as_str()
                    .filter(|s| matches!(*s, "edit" | "research"))
                    .ok_or("Choose edit or research.")?;
                if self.saved.kind.as_ref().is_some_and(|v| v != kind) {
                    return Err("The task intent is already set.".into());
                }
                let steps: Vec<String> = serde_json::from_value(args["steps"].clone()).map_err(|e| e.to_string())?;
                if steps.is_empty() || steps.len() > 8 || steps.iter().any(|s| s.trim().is_empty() || s.len() > 360) {
                    return Err("Use 1–8 short plan steps.".into());
                }
                self.saved.kind = Some(kind.into());
                self.saved.report.steps = steps;
                self.saved.report.status = "Working".into();
                self.event("Plan updated".into());
                self.save()?;
                Ok(json!({"accepted":true}))
            }
            "preview_changes" | "edit_draft" => {
                if self.saved.kind.as_deref() != Some("edit") {
                    return Err("Set an edit plan first.".into());
                }
                let mut data = args.clone();
                if let Some(expected) = data.as_object_mut().and_then(|v| v.remove("expected_revision"))
                    && expected.as_u64() != Some(u64::from(self.saved.report.revision))
                {
                    return Err(format!("Stale edit. Current task revision is {}.", self.saved.report.revision));
                }
                let mode = if name == "preview_changes" {
                    "replace".to_owned()
                } else {
                    data.as_object_mut()
                        .and_then(|v| v.remove("mode"))
                        .and_then(|s| s.as_str().map(String::from))
                        .ok_or("Supply append or replace.")?
                };
                let mut design: Design = serde_json::from_value(data).map_err(|e| e.to_string())?;
                if mode == "append" {
                    if let Some(old) = &self.tools.latest {
                        if !design.operations.is_empty()
                            && old.operations.ends_with(&design.operations)
                            && design.icon.is_none()
                        {
                            return Ok(json!({"already_applied":true,"revision":self.saved.report.revision}));
                        }
                        let mut ops = old.operations.clone();
                        ops.append(&mut design.operations);
                        design.operations = ops;
                        if design.icon.is_none() {
                            design.icon = old.icon.clone();
                        }
                    }
                } else if mode != "replace" {
                    return Err("Unknown draft edit mode.".into());
                }
                self.materialize(design, false)
            }
            "inspect_result" => {
                let path = args.get("path").and_then(Value::as_str).unwrap_or("");
                if path.is_empty() {
                    return Ok(self.observed.clone());
                }
                self.observed.pointer(path).cloned().ok_or_else(|| "No such fact in the materialized draft.".into())
            }
            "verify_draft" => {
                let assertions: Vec<Assertion> =
                    serde_json::from_value(args["assertions"].clone()).map_err(|e| e.to_string())?;
                if self.tools.latest.is_none() || assertions.is_empty() {
                    return Err("Make an edit and supply at least one concrete assertion.".into());
                }
                let results = verification::check(&self.observed, &assertions)?;
                let uncovered = verification::uncovered(
                    self.saved.baseline.as_ref().unwrap_or(&Value::Null),
                    &self.observed,
                    &results,
                );
                let passed = self.saved.baseline.as_ref() != Some(&self.observed)
                    && uncovered.is_empty()
                    && results.iter().all(|r| r.passed);
                self.saved.report.checks = results;
                self.saved.assertions = assertions;
                self.verified = passed.then_some(self.saved.report.revision);
                self.event(format!(
                    "Revision {} · checks {}",
                    self.saved.report.revision,
                    if passed { "passed" } else { "failed" }
                ));
                self.save()?;
                Ok(json!({"passed":passed,"checks":self.saved.report.checks,"missing_checks_for":uncovered}))
            }
            "finish_task" => {
                let summary =
                    args["summary"].as_str().filter(|s| !s.trim().is_empty()).ok_or("Summarize the result.")?;
                match self.saved.kind.as_deref() {
                    Some("edit")
                        if self.tools.latest.is_some() && self.verified == Some(self.saved.report.revision) => {}
                    Some("research") if self.reads > 0 => {}
                    _ => return Err(
                        "Complete the plan and verify the latest edit (or inspect actual records for a research task)."
                            .into(),
                    ),
                }
                self.saved.report.status = if self.saved.kind.as_deref() == Some("edit") {
                    "Verified · ready for review"
                } else {
                    "Research complete"
                }
                .into();
                self.event(summary.chars().take(700).collect());
                self.save()?;
                self.terminal = true;
                Ok(json!({"completed":true,"saved_to_database":false}))
            }
            "ask_for_decision" => {
                let q =
                    args["question"].as_str().filter(|s| !s.trim().is_empty()).ok_or("Supply the missing decision.")?;
                self.saved.report.status = "Awaiting your decision".into();
                self.event(q.chars().take(700).collect());
                self.save()?;
                self.terminal = true;
                self.paused = true;
                Ok(json!({"paused":true}))
            }
            _ => {
                let result = self.tools.call(name, args)?;
                if name != "describe_operation" {
                    self.reads += 1;
                }
                self.event(format!("Read · {name}"));
                Ok(result)
            }
        }
    }
}

pub(super) struct TaskResult {
    pub text: String,
    pub design: Option<Design>,
}

pub(super) fn drive(
    tools: &mut DesignTools<'_>,
    session: &transport::TransportSession,
    cancel: &AtomicBool,
    scope: Scope,
    goal: &str,
    resume: bool,
    exact: Option<&str>,
    prompt: &str,
    all_tools: &[Value],
) -> Result<TaskResult, String> {
    let (path, mut saved) = open_journal(&scope.folder(), &scope, goal, resume, exact)?;
    saved.report.reference =
        Some((scope.clone(), path.file_name().ok_or("Missing checkpoint name.")?.to_string_lossy().into_owned()));
    let mut run = Run {
        tools,
        path,
        saved,
        observed: Value::Null,
        verified: None,
        reads: 0,
        terminal: false,
        paused: false,
        progress: 0,
    };
    let restore_ready =
        resume && goal == "Resume the saved task." && run.saved.report.status == "Verified · ready for review";
    let saved_checks = run.saved.assertions.clone();
    if resume && let Some(draft) = run.saved.draft.clone() {
        let tree = TreeRef::new(scope.stage, scope.slot);
        let base = run.tools.session.clone();
        let donor = draft.clone();
        let extra = run.tools.reader.query(move |repo| {
            ysm_agent::load_draft(&base, tree, &donor, repo).map_err(ysm_data::DataError::Invalid)
        })?;
        run.tools.inputs.records.extend(extra.records);
        run.tools.inputs.displays.extend(extra.displays);
        run.tools.inputs.states.extend(extra.states);
        let ops = draft.resolved_operations(run.tools.session)?;
        run.materialize(
            Design {
                title: draft.title,
                operations: ops,
                icon: draft.icon.map(serde_json::from_value).transpose().map_err(|e| e.to_string())?,
                assertions: Vec::new(),
            },
            true,
        )?;
    }
    if restore_ready && run.tools.latest.is_some() && !saved_checks.is_empty() {
        let checked = run.call("verify_draft", &json!({"assertions":saved_checks}))?;
        if checked["passed"] != true {
            return Err("Saved checks no longer pass. Review a fresh draft.".into());
        }
        run.call(
            "finish_task",
            &json!({"summary":"Recovered the verified draft and rechecked it against the selected game data."}),
        )?;
        let design = run.tools.latest.take().map(|mut d| {
            d.assertions = saved_checks;
            d
        });
        return Ok(TaskResult {
            text: "Recovered the verified draft. The current selection passes its checks.".into(),
            design,
        });
    }
    if resume
        && !goal.is_empty()
        && goal != "Resume the saved task."
        && run.saved.followups.last().is_none_or(|prior| prior != goal)
    {
        run.saved.followups.push(goal.to_owned());
    }
    run.saved.report.status = "Working".into();
    run.publish();
    run.save()?;
    let instruction = include_str!("agent-mode.md");
    let initial = format!(
        "{instruction}\n{prompt}\nTask objective: {}\nSaved plan and progress: {}\nAdditional user decisions: {}\nCurrent follow-up: {goal}",
        run.saved.report.goal,
        json!(run.saved.report),
        json!(run.saved.followups)
    );
    let tx = run.tools.updates.clone();
    let mut remaining_calls = 96usize;
    execute_turns(&mut run, cancel, initial, |run, prompt| {
        transport::discuss_with_tools(
            session,
            cancel,
            prompt,
            |delta| {
                let _ = tx.send(Update::Text(delta));
            },
            |usage| record_usage(&tx, usage),
            all_tools,
            |name, args| {
                if remaining_calls == 0 {
                    return Err("Tool limit reached. Resume the saved task to continue.".into());
                }
                remaining_calls -= 1;
                let result = run.call(name, args);
                if let Err(reason) = &result {
                    let prior = run.progress;
                    run.event(format!("{name} · {}", reason.chars().take(240).collect::<String>()));
                    run.progress = prior;
                }
                result
            },
        )
    })
}

fn execute_turns(
    run: &mut Run<'_, '_>,
    cancel: &AtomicBool,
    mut next: String,
    mut turn: impl FnMut(&mut Run<'_, '_>, &str) -> Result<String, String>,
) -> Result<TaskResult, String> {
    let tx = run.tools.updates.clone();
    let mut unchanged = 0;
    for _ in 0..8 {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let previous = run.progress;
        let result = turn(run, &next);
        let text = match result {
            Ok(text) => text,
            Err(_) if run.terminal => {
                run.saved.report.events.last().cloned().unwrap_or_else(|| run.saved.report.status.clone())
            }
            Err(error) => {
                run.saved.report.status = if cancel.load(Ordering::Acquire) { "Stopped" } else { "Interrupted" }.into();
                run.publish();
                run.save()?;
                return Err(error);
            }
        };
        if run.terminal {
            let design = if run.paused {
                None
            } else {
                run.tools.latest.take().map(|mut d| {
                    d.assertions = run.saved.assertions.clone();
                    d
                })
            };
            return Ok(TaskResult { text, design });
        }
        unchanged = if run.progress == previous { unchanged + 1 } else { 0 };
        if unchanged >= 2 {
            break;
        }
        let _ = tx.send(Update::Text("\n\n".into()));
        next = format!(
            "Continue the unfinished task on the same thread. Use the editor tools now. Revision {}, checks passed = {}. Call finish_task only after meeting the user's objective; call ask_for_decision if genuinely blocked.",
            run.saved.report.revision,
            run.verified.is_some()
        );
    }
    run.saved.report.status =
        if cancel.load(Ordering::Acquire) { "Stopped" } else { "Paused · continuation limit" }.into();
    run.publish();
    run.save()?;
    Err(format!("{}. Your checkpoint is available under Resume last task.", run.saved.report.status))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::context::ContextRequest;
    use crate::worker::WorkerHandle;
    use ysm_data::{InMemoryRepository, SummonRepository, loader};
    #[test]
    fn interrupted_checkpoint_cannot_hide_an_older_valid_task() {
        let dir = tempfile::tempdir().unwrap();
        let scope = Scope { source: "demo".into(), summon_id: 1013, stage: 3, slot: 1 };
        let (original, saved) = open_journal(dir.path(), &scope, "balance", false, None).unwrap();
        assert_eq!(saved.report.goal, "balance");
        std::fs::write(dir.path().join("task-broken.json"), b"{").unwrap();
        let (picked, saved) = open_journal(dir.path(), &scope, "", true, None).unwrap();
        assert_eq!(original, picked);
        assert_eq!(saved.report.goal, "balance");
    }

    #[test]
    fn only_the_current_and_fully_checked_revision_can_finish() {
        let mut repo = InMemoryRepository::demo();
        let mut state = AppState::new(Default::default(), true);
        let summon = repo.summon_by_id(1013).unwrap().unwrap();
        state.session.load(loader::load_chain(&mut repo, &summon).unwrap());
        state.active_stage = 3;
        let tree = state.active_tree_ref();
        let scope = Scope::from_state(&state).unwrap();
        let mut inputs = ContextRequest::new(&state, tree, "stats").unwrap().load(&mut repo).unwrap();
        let snapshot = domain::context(&state.session, tree, &inputs);
        let (tx, _rx) = std::sync::mpsc::channel();
        let reader = WorkerHandle::spawn(eframe::egui::Context::default()).assistant_reader();
        let mut tools = DesignTools {
            snapshot,
            reader: &reader,
            session: &state.session,
            tree,
            selected_id: 1013,
            inputs: &mut inputs,
            updates: &tx,
            latest: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let (path, saved) = open_journal(dir.path(), &scope, "balance", false, None).unwrap();
        let mut run = Run {
            tools: &mut tools,
            path,
            saved,
            observed: Value::Null,
            verified: None,
            reads: 0,
            terminal: false,
            paused: false,
            progress: 0,
        };
        let edit = |s| json!({"mode":"replace","title":"balance","operations":[{"op":"balance_stats","summon_id":1013,"base":{"str":s}}]});
        let done = json!({"summary":"Reviewed"});
        let test = |v| json!({"assertions":[{"path":"/stats/1013/base/str","equals":v}]});
        run.call("plan_task", &json!({"kind":"edit","steps":["Tune strength","Verify change"]})).unwrap();
        run.call("edit_draft", &edit(53)).unwrap();
        assert!(!run.call("verify_draft", &test(52)).unwrap()["passed"].as_bool().unwrap());
        assert!(run.call("finish_task", &done).is_err());
        let unrelated = json!({"assertions":[{"path":"/selected/stage","equals":3}]});
        assert_eq!(run.call("verify_draft", &unrelated).unwrap()["passed"], false);
        assert_eq!(run.call("verify_draft", &test(53)).unwrap()["passed"], true);
        run.call("edit_draft", &edit(54)).unwrap();
        assert!(run.call("finish_task", &done).is_err());
        assert!(run.call("edit_draft", &edit(-1)).is_err());
        assert_eq!(run.call("inspect_result", &json!({"path":"/stats/1013/base/str"})).unwrap(), 54);
        assert_eq!(run.call("verify_draft", &test(54)).unwrap()["passed"], true);
        let mut turns = 0;
        let result = execute_turns(&mut run, &AtomicBool::new(false), "Start".into(), |run, prompt| {
            turns += 1;
            if turns == 1 {
                return Ok("I will check the result.".into());
            }
            assert!(prompt.contains("Continue the unfinished task"));
            run.call("finish_task", &done)?;
            Ok("Verified.".into())
        })
        .unwrap();
        assert_eq!(turns, 2);
        let saved = std::fs::read(&run.path).unwrap();
        let design = result.design.unwrap();
        assert!(run.materialize(design.clone(), true).is_ok());
        assert_eq!(run.saved.report.revision, 2);
        assert_eq!(std::fs::read(&run.path).unwrap(), saved);
        run.saved.stamp = Some("different donor fingerprint".into());
        assert!(run.materialize(design, true).is_err());
        assert_eq!(std::fs::read(&run.path).unwrap(), saved);
        assert!(!state.session.has_changes());
    }
}
