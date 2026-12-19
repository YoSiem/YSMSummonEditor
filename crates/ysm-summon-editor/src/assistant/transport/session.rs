use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ysm_data::assistant_usage::TokenUsage;

use super::{CANCELLED, Cli, IO_ERROR, MAX_REPLY, RPC_ERROR, Rpc, SIGN_IN, configure};

/// One in-memory provider conversation per editor chat. Cloning shares it with its background jobs.
#[derive(Clone, Default)]
pub(crate) struct TransportSession(Arc<Mutex<Option<Connection>>>);

struct Connection {
    process: Process,
    rpc: Rpc,
    catalog: PathBuf,
    specs: Vec<Value>,
}

struct Process {
    child: Child,
    _cli: Cli,
}

impl Drop for Process {
    fn drop(&mut self) {
        // Release Codex's SQLite/file handles before TempDir cleans up, including on app exit.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Connection {
    fn open(specs: Vec<Value>) -> Result<Self, String> {
        let cli = Cli::new()?;
        if !cli.authenticated()? {
            return Err(SIGN_IN.into());
        }
        let mut cmd = cli.command();
        cmd.args(["app-server", "--stdio", "--strict-config"]);
        let catalog = configure(&mut cmd, &cli)?;
        let child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|_| RPC_ERROR)?;
        let mut process = Process { child, _cli: cli };
        let child = &mut process.child;
        let mut stdin = child.stdin.take().ok_or(RPC_ERROR)?;
        let mut stdout = BufReader::new(child.stdout.take().ok_or(RPC_ERROR)?);
        let (input, writes) = mpsc::channel::<Vec<u8>>();
        let (reads, output) = mpsc::sync_channel(32);
        thread::Builder::new()
            .name("ysm-codex-write".into())
            .spawn(move || {
                for line in writes {
                    if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| IO_ERROR)?;
        thread::Builder::new()
            .name("ysm-codex-read".into())
            .spawn(move || {
                loop {
                    let mut line = Vec::new();
                    if stdout.by_ref().take(8 * MAX_REPLY).read_until(b'\n', &mut line).is_err()
                        || line.last() != Some(&b'\n')
                    {
                        break;
                    }
                    let Ok(message) = serde_json::from_slice(&line) else {
                        break;
                    };
                    if reads.send(message).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| IO_ERROR)?;
        let rpc = Rpc {
            input,
            output,
            thread_id: None,
            account_id: None,
            total: TokenUsage::default(),
            in_flight: false,
            deadline: Instant::now(),
            id: 0,
            pending_turn: VecDeque::new(),
        };
        Ok(Self { process, rpc, catalog, specs })
    }
}

fn interrupt_on_cancel(
    cancel: &AtomicBool,
    started: mpsc::Receiver<(String, String)>,
    input: mpsc::Sender<Vec<u8>>,
    child: &mut Child,
) {
    let mut turn = None;
    let mut cancelled_at = None;
    let mut interrupted = false;
    loop {
        match started.recv_timeout(Duration::from_millis(40)) {
            Ok(ids) => turn = Some(ids),
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if !cancel.load(Ordering::Acquire) {
            continue;
        }
        let since = cancelled_at.get_or_insert_with(Instant::now);
        if !interrupted && let Some((thread_id, turn_id)) = &turn {
            let request = json!({"id": format!("editor-interrupt-{turn_id}"), "method":"turn/interrupt",
                                 "params":{"threadId":thread_id, "turnId":turn_id}});
            let mut line = request.to_string().into_bytes();
            line.push(b'\n');
            let _ = input.send(line);
            interrupted = true;
        }
        if since.elapsed() >= Duration::from_secs(10) {
            let _ = child.kill();
            return;
        }
    }
}

pub(crate) fn discuss_with_tools(
    session: &TransportSession,
    cancel: &AtomicBool,
    prompt: &str,
    on_delta: impl FnMut(String),
    mut on_usage: impl FnMut(TokenUsage),
    specs: &[Value],
    on_tool: impl FnMut(&str, &Value) -> Result<Value, String>,
) -> Result<String, String> {
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    let mut specs = specs.to_vec();
    let mut names = HashSet::new();
    for spec in &mut specs {
        let name = spec["name"].as_str().ok_or("Invalid editor tool name.")?;
        if name.is_empty()
            || !names.insert(name.to_owned())
            || !spec["inputSchema"].is_object()
            || (!spec["type"].is_null() && spec["type"] != "function")
        {
            return Err("The editor supplied an invalid or duplicate tool definition.".into());
        }
        spec["type"] = json!("function");
        spec["deferLoading"] = json!(false);
    }
    let mut slot = session.0.try_lock().map_err(|error| match error {
        std::sync::TryLockError::WouldBlock => "A model turn is already running in this chat.",
        std::sync::TryLockError::Poisoned(_) => "The assistant stopped unexpectedly. Start a new chat.",
    })?;
    if slot.is_none() {
        *slot = Some(Connection::open(specs.clone())?);
    }
    let host = slot.as_mut().ok_or(RPC_ERROR)?;
    if !specs.iter().all(|spec| host.specs.contains(spec)) {
        return Err("This turn requests a tool outside the conversation's original tool catalog.".into());
    }
    let child = &mut host.process.child;
    if host.rpc.in_flight || child.try_wait().map_err(|_| RPC_ERROR)?.is_some() {
        return Err("The Codex session disconnected. Start a new chat to reconnect.".into());
    }
    let before = host.rpc.total;
    host.rpc.deadline = Instant::now() + Duration::from_secs(if specs.is_empty() { 180 } else { 600 });
    let result = thread::scope(|scope| {
        let (active, watch) = mpsc::channel();
        let input = host.rpc.input.clone();
        thread::Builder::new()
            .name("ysm-codex-interrupt".into())
            .spawn_scoped(scope, move || interrupt_on_cancel(cancel, watch, input, child))
            .map_err(|_| IO_ERROR)?;
        if host.rpc.thread_id.is_none() {
            host.rpc.initialize_thread(&host.specs, &host.catalog)?;
        } else {
            host.rpc.check_account()?;
        }
        host.rpc.discuss(prompt, cancel, &active, on_delta, &specs, on_tool)
    });
    let total = host.rpc.total;
    if before != total {
        on_usage(TokenUsage {
            input: total.input.saturating_sub(before.input),
            cached_input: total.cached_input.saturating_sub(before.cached_input),
            output: total.output.saturating_sub(before.output),
        });
    }
    if host.rpc.thread_id.is_none() {
        // Nothing has entered model history yet; a later send can retry initialization.
        *slot = None;
    } else if host.rpc.in_flight {
        // A protocol/pipe failure left the model turn unaccounted for. Do not start a second one.
        let _ = host.process.child.kill();
    }
    if cancel.load(Ordering::Acquire) { Err(CANCELLED.into()) } else { result }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_before_dispatch_does_not_open_a_provider_session() {
        let session = TransportSession::default();
        let result =
            discuss_with_tools(&session, &AtomicBool::new(true), "queued", |_| {}, |_| {}, &[], |_, _| unreachable!());
        assert_eq!(result, Err(CANCELLED.to_owned()));
        assert!(session.0.lock().unwrap().is_none());
        assert!(Arc::ptr_eq(&session.0, &session.clone().0));
        assert!(!Arc::ptr_eq(&session.0, &TransportSession::default().0));
    }

    #[test]
    fn interrupted_and_repeated_usage_events_preserve_the_same_thread_and_meter() {
        let (input, requests) = mpsc::channel();
        let (events, output) = mpsc::channel();
        let mut rpc = Rpc {
            input,
            output,
            thread_id: Some("chat".into()),
            account_id: None,
            in_flight: false,
            total: TokenUsage::default(),
            deadline: Instant::now() + Duration::from_secs(2),
            id: 0,
            pending_turn: VecDeque::new(),
        };
        let (active, _watch) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        for (id, status, input, output) in
            [(1, "completed", 90, 5), (2, "interrupted", 90, 5), (3, "completed", 240, 9)]
        {
            let turn = format!("turn-{id}");
            // Include an early notification that races turn/start.
            events
                .send(json!({"method":"thread/tokenUsage/updated","params":{
                "threadId":"chat","turnId":turn,"tokenUsage":{"total":{
                    "inputTokens":input,"cachedInputTokens":12,"outputTokens":output}}}}))
                .unwrap();
            events.send(json!({"id":id, "result":{"turn":{"id":turn}}})).unwrap();
            events
                .send(json!({"method":"item/completed","params":{
                "threadId":"chat","turnId":turn,"item":{"type":"agentMessage","text":"ok"}}}))
                .unwrap();
            events
                .send(json!({"method":"turn/completed","params":{
                "threadId":"chat","turn":{"id":turn,"status":status}}}))
                .unwrap();
            let result = rpc.discuss("next", &cancel, &active, |_| {}, &[], |_, _| unreachable!());
            assert_eq!(result, if status == "interrupted" { Err(CANCELLED.into()) } else { Ok("ok".into()) });
            let request: Value = serde_json::from_slice(&requests.try_recv().unwrap()).unwrap();
            assert_eq!(request["method"], "turn/start");
            assert_eq!(request["params"]["threadId"], "chat");
            assert!(!rpc.in_flight);
            assert_eq!(rpc.total, TokenUsage { input, cached_input: 12, output });
        }
    }
}
