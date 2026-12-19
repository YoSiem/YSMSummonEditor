mod art;
mod context;
mod design;
mod exchange;
pub(crate) use exchange::read_draft;
mod preview;
mod research;
mod selection;
mod task_run;
mod transport;
mod window;
pub(crate) use transport::{MODEL, login, login_status};

use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;

use serde::Serialize;
use serde_json::{Value, json};
use ysm_core::assistant::{self as domain, Inputs};
use ysm_core::commit::CommitRequest;
use ysm_core::review::{ReviewRow, build_review_rows};
use ysm_core::session::TreeRef;

use crate::state::AppState;
use crate::worker::{AssistantReader, Command, WorkerHandle};
use art::Icon;
pub use context::ContextRequest;
use design::{Attachment, Design, DesignTools};
use ysm_data::assistant_usage::{self, TokenUsage};

#[derive(Serialize)]
struct Message {
    role: &'static str,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    proposal: Option<Value>,
    #[serde(skip)]
    run: Option<task_run::RunReport>,
    #[serde(skip)]
    attachment: Option<Box<Attachment>>,
}

struct Target {
    generation: u64,
    tree: TreeRef,
    before: Box<CommitRequest>,
}

impl Target {
    fn matches(&self, state: &AppState, generation: u64) -> bool {
        self.generation == generation
            && self.tree == state.active_tree_ref()
            && state.session.is_loaded()
            && *self.before == state.session.build_commit_request()
    }
}

struct Proposal {
    target: Target,
    inputs: Box<Inputs>,
    design: Design,
    review: Vec<ReviewRow>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Task {
    Discuss,
    Agent,
    Resume,
    Import,
    Prepare,
}

enum Update {
    Text(String),
    Run(task_run::RunReport),
    Finished(Result<Outcome, String>),
    UsageError(String),
    Tool(String),
    Design(Box<Attachment>),
}

enum Outcome {
    Discussion(String, Target, Option<Box<Inputs>>),
    Answer(Box<Proposal>),
    TaskFinished(String, Option<Box<Proposal>>),
}

#[derive(Default)]
pub struct Chat {
    transport: transport::TransportSession,
    cancel: Arc<AtomicBool>,
    pub agent_mode: bool,
    run_report: Option<task_run::RunReport>,
    pub open: bool,
    pub draft: String,
    messages: Vec<Message>,
    pending_context: Option<(Task, Target)>,
    job: Option<(Task, Receiver<Update>)>,
    streaming: String,
    discussed_target: Option<Target>,
    discussed_inputs: Option<Box<Inputs>>,
    proposal: Option<Box<Proposal>>,
    live_design: Option<Box<Attachment>>,
    current_tool: Option<String>,
}

impl Chat {
    pub fn busy(&self) -> bool {
        self.pending_context.is_some() || self.job.is_some()
    }

    fn note(&mut self, role: &'static str, text: String) {
        self.messages.push(Message { role, text, proposal: None, run: None, attachment: None });
    }

    fn start(&mut self, kind: Task, work: impl FnOnce(&Sender<Update>) -> Result<Outcome, String> + Send + 'static) {
        self.streaming.clear();
        self.live_design = None;
        self.current_tool = None;
        let (tx, rx) = mpsc::channel();
        match thread::Builder::new().name("ysm-chatgpt".into()).spawn(move || {
            let result = work(&tx);
            let _ = tx.send(Update::Finished(result));
        }) {
            Ok(_) => self.job = Some((kind, rx)),
            Err(e) => self.failed(e.to_string()),
        }
    }

    pub fn send(&mut self, state: &AppState, generation: u64, worker: &WorkerHandle) {
        let question = self.draft.trim();
        if self.busy() || question.is_empty() {
            return;
        }
        self.discussed_target = None;
        self.discussed_inputs = None;
        let mode = if !self.agent_mode {
            Task::Discuss
        } else if self.previous_task(state).is_some_and(|r| {
            matches!(
                r.status.as_str(),
                "Awaiting your decision" | "Stopped" | "Interrupted" | "Paused · continuation limit"
            )
        }) {
            Task::Resume
        } else {
            Task::Agent
        };
        let question = std::mem::take(&mut self.draft);
        self.note("user", question.trim().to_owned());
        self.request_context(mode, state, generation, worker);
    }

    fn previous_task(&self, state: &AppState) -> Option<&task_run::RunReport> {
        let scope = task_run::Scope::from_state(state)?;
        self.messages
            .iter()
            .rev()
            .filter_map(|m| m.run.as_ref())
            .find(|r| r.reference.as_ref().is_some_and(|(s, _)| s == &scope))
    }

    pub fn stop(&mut self) {
        if self.busy() {
            self.cancel.store(true, Ordering::Release);
        }
    }

    pub fn resume(&mut self, state: &AppState, generation: u64, worker: &WorkerHandle) {
        if self.busy() {
            return;
        }
        let update = std::mem::take(&mut self.draft);
        self.note("user", if update.trim().is_empty() { "Resume the saved task.".into() } else { update });
        self.agent_mode = true;
        self.request_context(Task::Resume, state, generation, worker);
    }

    pub fn prepare(&mut self, state: &AppState, generation: u64, worker: &WorkerHandle) {
        if !self.can_prepare() {
            return;
        }
        if !self.discussed_target.as_ref().is_some_and(|t| t.matches(state, generation)) {
            self.failed("The selected form, tree or staged edits changed. Discuss the current selection before preparing changes.".into());
            return;
        }
        if let Some(design) = self.messages.last().and_then(|m| m.attachment.as_ref()).map(|a| a.design.clone())
            && let Some(inputs) = self.discussed_inputs.take()
            && let Some(target) = self.discussed_target.take()
        {
            // Use exactly the donors and staged values that produced the cards the user reviewed.
            let session = state.session.clone();
            self.start(Task::Prepare, move |_| reviewed(&session, target, inputs, design));
        } else {
            self.request_context(Task::Prepare, state, generation, worker);
        }
    }

    fn can_prepare(&self) -> bool {
        !self.busy()
            && self.draft.trim().is_empty()
            && self.proposal.is_none()
            && self.discussed_target.is_some()
            && self
                .messages
                .iter()
                .rev()
                .find(|m| matches!(m.role, "assistant" | "user" | "editor"))
                .is_some_and(|m| m.role == "assistant")
    }

    fn request_context(&mut self, task: Task, state: &AppState, generation: u64, worker: &WorkerHandle) {
        self.cancel = Arc::default();
        let tree = state.active_tree_ref();
        let topics = self
            .messages
            .iter()
            .rev()
            .filter(|m| m.role == "user")
            .take(4)
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let Some(mut request) = ContextRequest::new(state, tree, &topics) else {
            self.failed("Select a summon and an evolution first.".into());
            return;
        };
        if let Some(design) = self.messages.iter().rev().filter_map(|m| m.attachment.as_ref()).next() {
            request.include_design(&design.design);
        }
        if self.proposal.take().is_some() {
            self.note("editor", "The previous proposal was superseded without staging.".into());
        }
        self.pending_context =
            Some((task, Target { generation, tree, before: Box::new(state.session.build_commit_request()) }));
        worker.send(Command::AssistantInputs(request));
    }

    pub fn receive_inputs(
        &mut self,
        result: Result<Box<Inputs>, String>,
        state: &AppState,
        generation: u64,
        reader: AssistantReader,
    ) {
        let Some((task, target)) = self.pending_context.take() else {
            return;
        };
        if self.cancel.load(Ordering::Acquire) {
            self.note("editor", "Stopped.".into());
            return;
        }
        let inputs = match result {
            Ok(x) => x,
            Err(e) => {
                self.failed(e);
                return;
            }
        };
        if !target.matches(state, generation) {
            self.failed("The selection or its edits changed. Send your request again.".into());
            return;
        }
        let session = state.session.clone();
        let goal = self.messages.iter().rev().find(|m| m.role == "user").map(|m| m.text.clone()).unwrap_or_default();
        let Some(scope) = task_run::Scope::from_state(state) else {
            self.failed("Select an evolution first.".into());
            return;
        };
        let session_handle = self.transport.clone();
        let cancel = Arc::clone(&self.cancel);
        let reader = reader.cancellable(Arc::clone(&cancel));
        let resume_file = self.previous_task(state).and_then(|r| r.reference.as_ref()).map(|(_, name)| name.clone());
        if matches!(task, Task::Agent | Task::Resume) {
            self.run_report = None;
        }
        let last_design = self.messages.iter().rev().find_map(|m| m.proposal.as_ref()).cloned();
        self.start(task, move |tx| {
            let mut inputs = inputs;
            let selected_id = session
                .chain()
                .and_then(|chain| chain.stage(target.tree.stage))
                .ok_or("Select an evolution first.")?
                .summon_id;
            let snapshot = domain::context(&session, target.tree, &inputs);
            let game = selection::overview(&snapshot);
            let phase = if task == Task::Prepare {
                "The user clicked Prepare changes. Use preview_changes for the agreed design."
            } else {
                "Discuss the latest message with the user."
            };
            let prompt = format!(
                "{}\n{}\n{}\n{phase}\nCurrent editor snapshot:\n{game}\nLast preview (historical, if present): {last_design:?}\nLatest user message: {goal}",
                include_str!("discussion.md"),
                include_str!("instructions.md"),
                domain::INSTRUCTIONS
            );
            let mut tools = DesignTools {
                snapshot,
                reader: &reader,
                session: &session,
                tree: target.tree,
                selected_id,
                inputs: &mut inputs,
                updates: tx,
                latest: None,
            };
            let mut catalog=design::specs();
            catalog.extend(task_run::specs());
            if matches!(task,Task::Agent|Task::Resume){
                let run=task_run::drive(&mut tools,&session_handle,&cancel,scope,&goal,task==Task::Resume,resume_file.as_deref(),&prompt,&catalog)?;
                let proposal=if let Some(design)=run.design {
                    Some(Box::new(review_proposal(&session,target,inputs,design)?))
                }else{None};
                return Ok(Outcome::TaskFinished(run.text,proposal));
            }
            let text=transport::discuss_with_tools(&session_handle,&cancel,&prompt,
                |delta| {let _=tx.send(Update::Text(delta));},|usage|record_usage(tx,usage),&catalog,
                |name,args| match name {
                    "plan_task"|"edit_draft"|"inspect_result"|"verify_draft"|"finish_task"|"ask_for_decision"=>Err("Discussion mode. Use the read tools and preview_changes. Run task enables the agent workspace.".into()),
                    _=>tools.call(name,args),
                })?;
            if task == Task::Discuss {
                let has_preview = tools.latest.is_some();
                return Ok(Outcome::Discussion(text, target, has_preview.then_some(inputs)));
            }
            let design =
                tools.latest.ok_or("No editable proposal was returned. Ask for a concrete design in the chat.")?;
            reviewed(&session, target, inputs, design)
        });
    }

    pub fn worker_stopped(&mut self) {
        if self.pending_context.take().is_some() {
            self.failed("The database worker stopped. Restart the editor.".into());
        }
    }

    pub fn repository_rebound(&mut self) {
        self.stop();
        if self.pending_context.take().is_some() {
            self.note("editor", "Database connection changed. Send the request again.".into());
        }
    }

    fn failed(&mut self, error: String) {
        #[cfg(debug_assertions)]
        eprintln!("assistant: {error}");
        self.note("error", error);
    }

    fn poll(&mut self, ctx: &eframe::egui::Context) {
        let Some((_, rx)) = &self.job else {
            return;
        };
        let outcome = loop {
            match rx.try_recv() {
                Ok(Update::Text(chunk)) => {
                    #[cfg(debug_assertions)]
                    if self.streaming.is_empty() && !chunk.is_empty() {
                        println!("assistant: receiving streamed reply");
                    }
                    self.current_tool = None;
                    self.streaming.push_str(&chunk);
                }
                Ok(Update::UsageError(error)) => self.messages.push(Message {
                    role: "error",
                    text: error,
                    proposal: None,
                    run: None,
                    attachment: None,
                }),
                Ok(Update::Run(report)) => {
                    #[cfg(debug_assertions)]
                    if std::env::var_os("YSM_DEV_SCRIPT").is_some() {
                        println!(
                            "agent task: {} rev={} checks={} last={}",
                            report.status,
                            report.revision,
                            report.checks.len(),
                            report.events.last().map(String::as_str).unwrap_or("")
                        );
                    }
                    self.run_report = Some(report);
                }
                Ok(Update::Tool(name)) => self.current_tool = Some(name),
                Ok(Update::Design(mut attachment)) => {
                    if let Some(icon) = &attachment.design.icon
                        && let Some(texture) = icon_texture(ctx, icon)
                    {
                        attachment.preview.set_icon(icon.name.clone(), texture);
                    }
                    self.live_design = Some(attachment);
                    self.current_tool = None;
                }
                Ok(Update::Finished(result)) => break result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => break Err("Assistant worker stopped unexpectedly.".into()),
            }
        };
        self.job = None;
        self.current_tool = None;
        self.streaming.clear();
        if self.cancel.load(Ordering::Acquire) {
            self.live_design = None;
            self.note("editor", "Stopped. No changes were staged.".into());
            if let Some(m) = self.messages.last_mut() {
                m.run = self.run_report.take();
            }
            return;
        }
        match outcome {
            Ok(Outcome::TaskFinished(text, proposal)) => {
                self.discussed_target = None;
                self.discussed_inputs = None;
                #[cfg(debug_assertions)]
                if std::env::var_os("YSM_DEV_SCRIPT").is_some() {
                    println!("agent result: {text}");
                }
                self.messages.push(Message {
                    role: "assistant",
                    text,
                    proposal: proposal.as_ref().map(|p| p.design.history()),
                    run: self.run_report.take(),
                    attachment: self.live_design.take(),
                });
                self.proposal = proposal;
            }
            Err(e) => {
                self.live_design = None;
                self.failed(e);
                if let Some(m) = self.messages.last_mut() {
                    m.run = self.run_report.take();
                }
            }
            Ok(Outcome::Discussion(text, target, inputs)) => {
                self.discussed_inputs = inputs;
                self.discussed_target = Some(target);
                #[cfg(debug_assertions)]
                if std::env::var_os("YSM_DEV_SCRIPT").is_some() {
                    println!("assistant discussion: {text}");
                }
                let attachment = self.live_design.take();
                self.messages.push(Message {
                    role: "assistant",
                    text,
                    proposal: attachment.as_ref().map(|a| a.design.history()),
                    run: None,
                    attachment,
                });
            }
            Ok(Outcome::Answer(p)) => {
                self.discussed_target = None;
                #[cfg(debug_assertions)]
                if std::env::var_os("YSM_DEV_SCRIPT").is_some() {
                    println!("assistant: reviewed {} operations", p.design.operations.len());
                }
                self.messages.push(Message {
                    role: "assistant",
                    text: format!("{} · Ready for review.", p.design.title),
                    proposal: Some(p.design.history()),
                    run: None,
                    attachment: self.live_design.take(),
                });
                self.proposal = Some(p);
            }
        }
    }

    /// Returns true when a new image must be indexed.
    pub fn apply(&mut self, state: &mut AppState, generation: u64) -> bool {
        let Some(p) = self.proposal.take() else {
            return false;
        };
        if !p.target.matches(state, generation) {
            self.failed("Selection or staged data changed since this proposal. Send a fresh request.".into());
            return false;
        }
        let root = Path::new(&state.settings.dump_folder_path);
        let result = state.session.transaction(|draft| {
            if !p.design.operations.is_empty() {
                domain::apply(draft, p.target.tree, &p.inputs, &json!(p.design.operations))?;
            }
            p.design.icon.as_ref().map(|icon| icon.save(root)).transpose()
        });
        match result {
            Ok(path) => {
                let mut msg = format!("Staged {} operations. Use Save to review.", p.design.operations.len());
                if let Some(name) = path.as_ref().and_then(|p| p.file_name()) {
                    msg.push_str(&format!(" Saved {} in the client dump folder.", name.to_string_lossy()));
                }
                #[cfg(debug_assertions)]
                println!("assistant: {msg}");
                self.note("editor", msg);
                path.is_some()
            }
            Err(e) => {
                self.failed(e);
                self.proposal = Some(p);
                false
            }
        }
    }
}

fn reviewed(
    session: &ysm_core::session::EditSession,
    target: Target,
    inputs: Box<Inputs>,
    design: Design,
) -> Result<Outcome, String> {
    review_proposal(session, target, inputs, design).map(|p| Outcome::Answer(Box::new(p)))
}

fn review_proposal(
    session: &ysm_core::session::EditSession,
    target: Target,
    inputs: Box<Inputs>,
    design: Design,
) -> Result<Proposal, String> {
    let mut draft = session.clone();
    domain::apply(&mut draft, target.tree, &inputs, &json!(design.operations))?;
    if !design.assertions.is_empty() {
        let facts = ysm_agent::draft_facts(
            &draft,
            target.tree,
            &inputs,
            &design.operations,
            design.icon.as_ref().map(|i| json!(i)).as_ref(),
        )?;
        let checks = domain::verification::check(&facts, &design.assertions)?;
        if let Some(c) = checks.iter().find(|r| !r.passed) {
            return Err(format!("Failed draft assertion {}: expected {}, observed {:?}", c.path, c.expected, c.actual));
        }
    }
    let review = build_review_rows(&draft, &draft.build_commit_request());
    Ok(Proposal { target, inputs, design, review })
}

fn icon_texture(ctx: &eframe::egui::Context, icon: &Icon) -> Option<eframe::egui::TextureHandle> {
    let image = image::load_from_memory(&icon.png().ok()?).ok()?.into_rgba8();
    let pixels = eframe::egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    );
    Some(ctx.load_texture(&icon.name, pixels, eframe::egui::TextureOptions::NEAREST))
}

fn record_usage(tx: &Sender<Update>, usage: TokenUsage) {
    if let Err(error) = assistant_usage::record(usage) {
        let _ = tx.send(Update::UsageError(format!("Could not save the local token counter: {error}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_discussed_stat_design_reaches_review_unchanged_and_only_stage_edits_the_session() {
        use ysm_data::{InMemoryRepository, SummonRepository, loader};
        let ctx = eframe::egui::Context::default();
        let mut repo = InMemoryRepository::demo();
        let summon = repo.summon_by_id(1013).unwrap().unwrap();
        let mut state = AppState::new(Default::default(), true);
        state.session.load(loader::load_chain(&mut repo, &summon).unwrap());
        state.active_stage = 3;
        let tree = state.active_tree_ref();
        let inputs = Box::new(ContextRequest::new(&state, tree, "STR").unwrap().load(&mut repo).unwrap());
        let design = Design {
            title: "Redistribute points".into(),
            operations: vec![json!({"op":"balance_stats","summon_id":1013,"base":{"str":99}})],
            icon: None,
            assertions: Vec::new(),
        };
        let before = state.session.build_commit_request();
        let target = Target { generation: 1, tree, before: Box::new(before.clone()) };
        let preview = preview::Preview::build(&state.session, tree, &inputs, &json!(design.operations), |query| {
            repo.skill_tooltip_data(query).map_err(|e| e.to_string())
        })
        .unwrap();
        let (tx, rx) = mpsc::channel();
        let mut chat = Chat { job: Some((Task::Discuss, rx)), ..Default::default() };
        tx.send(Update::Design(Box::new(Attachment { design: design.clone(), preview }))).unwrap();
        tx.send(Update::Finished(Ok(Outcome::Discussion("Try this.".into(), target, Some(inputs))))).unwrap();
        chat.poll(&ctx);
        assert!(chat.messages.last().unwrap().attachment.is_some());
        assert_eq!(state.session.build_commit_request(), before);
        // No connected repository or model is required to prepare a materialized design.
        let worker = WorkerHandle::spawn(ctx.clone());
        chat.prepare(&state, 1, &worker);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while chat.busy() && std::time::Instant::now() < deadline {
            chat.poll(&ctx);
            thread::yield_now();
        }
        assert_eq!(chat.proposal.as_ref().unwrap().design.operations, design.operations);
        assert_eq!(state.session.build_commit_request(), before);
        chat.apply(&mut state, 1);
        assert!(state.session.has_changes());
        assert!(chat.messages[0].attachment.is_some());
    }

    #[test]
    fn discussion_streams_before_completion_and_never_creates_a_proposal() {
        let (tx, rx) = mpsc::channel();
        let mut chat = Chat { job: Some((Task::Discuss, rx)), ..Default::default() };
        let ctx = eframe::egui::Context::default();
        tx.send(Update::Text("Keep ".into())).unwrap();
        chat.poll(&ctx);
        assert_eq!(chat.streaming, "Keep ");
        assert!(chat.messages.is_empty() && chat.busy());
        tx.send(Update::Text("VIT".into())).unwrap();
        chat.poll(&ctx);
        assert_eq!(chat.streaming, "Keep VIT");
        assert!(!chat.can_prepare());
        tx.send(Update::Finished(Ok(Outcome::Discussion(
            "Keep VIT".into(),
            Target { generation: 1, tree: TreeRef::new(3, 1), before: Box::default() },
            None,
        ))))
        .unwrap();
        chat.poll(&ctx);
        assert!(chat.can_prepare());
        assert!(chat.proposal.is_none());
        assert_eq!(chat.messages[0].text, "Keep VIT");
        chat.draft = "One more change".into();
        assert!(!chat.can_prepare());
    }
}
