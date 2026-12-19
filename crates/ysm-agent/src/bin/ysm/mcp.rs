//! MCP JSON-RPC dispatcher for the 2026 per-request protocol and initialize-based clients.
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::{Backend, Workspace};
mod stdio;
pub(super) use stdio::serve;

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const SUPPORTED: [&str; 5] = [MODERN, LEGACY[0], LEGACY[1], LEGACY[2], LEGACY[3]];
const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const INFO_KEY: &str = "io.modelcontextprotocol/serverInfo";
const INSTRUCTIONS: &str = "Call workspace_info for the embedded agent guide and exact operation schema. Search and inspect database resources; select a target and stage a reusable draft. review_changes reports shared-data questions or a ready token. Use answer_review as needed, export_sql to inspect SQL, and commit_changes only when the reviewed save is authorized. A committed result includes database readback. Open a separate workspace for each conversation.";
const MAX_WORKSPACES: usize = 32;
const IDLE: Duration = Duration::from_secs(30 * 60);

fn info() -> Value {
    json!({"name":"ysm","version":env!("CARGO_PKG_VERSION")})
}

struct Server {
    backend: Backend,
    legacy: Option<String>,
    initialized: bool,
    implicit: Option<Workspace>,
    workspaces: HashMap<String, (Instant, Workspace)>,
}

struct Fault {
    code: i32,
    message: String,
    data: Option<Value>,
}

impl Fault {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), data: None }
    }
    fn params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }
    fn reply(self, id: Value) -> Value {
        let mut err = json!({"code":self.code,"message":self.message});
        if let Some(data) = self.data {
            err["data"] = data;
        }
        json!({"jsonrpc":"2.0","id":id,"error":err})
    }
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

impl Server {
    fn new(backend: Backend) -> Self {
        Self { backend, legacy: None, initialized: false, implicit: None, workspaces: HashMap::new() }
    }

    fn handle(&mut self, message: &Value) -> Option<Value> {
        // This handshake revision requires JSON-RPC batch reception. Later revisions removed it.
        if let Some(batch) = message.as_array()
            && self.legacy.as_deref() == Some("2025-03-26")
            && !batch.is_empty()
        {
            let replies: Vec<_> = batch.iter().filter_map(|entry| self.handle_one(entry)).collect();
            return (!replies.is_empty()).then_some(Value::Array(replies));
        }
        self.handle_one(message)
    }

    fn handle_one(&mut self, message: &Value) -> Option<Value> {
        let Ok((method, id, params)) = envelope(message) else {
            return Some(Fault::new(-32600, "Invalid JSON-RPC request").reply(Value::Null));
        };
        let Some(id) = id else {
            if method == "notifications/initialized" && self.legacy.is_some() {
                self.initialized = true;
            }
            return None;
        };
        let result = self.request(method, params);
        Some(match result {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(e) => e.reply(id.clone()),
        })
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, Fault> {
        if !params.is_null() && !params.is_object() {
            return Err(Fault::params("params must be an object"));
        }
        let meta = &params["_meta"];
        let modern = meta.get(VERSION_KEY).is_some();
        if !modern && (meta.get(CAPABILITIES_KEY).is_some() || meta.get("io.modelcontextprotocol/clientInfo").is_some())
        {
            return Err(Fault::params("Missing per-request MCP protocol version"));
        }
        if modern {
            let version = meta[VERSION_KEY].as_str().ok_or_else(|| Fault::params("Missing protocol version string"))?;
            if version != MODERN {
                return Err(Fault {
                    code: -32022,
                    message: "Unsupported protocol version".into(),
                    data: Some(json!({"supported":SUPPORTED,"requested":version})),
                });
            }
            if !meta[CAPABILITIES_KEY].is_object() {
                return Err(Fault::params("Missing per-request client capabilities"));
            }
        } else if method == "initialize" {
            if self.legacy.is_some() {
                return Err(Fault::new(-32600, "Already initialized"));
            }
            let offered = params["protocolVersion"].as_str().ok_or_else(|| Fault::params("Missing protocolVersion"))?;
            if !params["capabilities"].is_object()
                || !params["clientInfo"]["name"].is_string()
                || !params["clientInfo"]["version"].is_string()
            {
                return Err(Fault::params("initialize requires clientInfo and capabilities"));
            }
            let v = if LEGACY.contains(&offered) { offered } else { LEGACY[0] };
            self.legacy = Some(v.into());
            return Ok(
                json!({"protocolVersion":v,"capabilities":{"tools":{}},"serverInfo":info(),"instructions":INSTRUCTIONS}),
            );
        } else if method != "ping" && !self.initialized {
            return Err(Fault::params(
                "Send initialize and notifications/initialized, or supply per-request MCP version and capabilities.",
            ));
        }
        let mut result = match method {
            "server/discover" if modern => {
                json!({"supportedVersions":SUPPORTED,"capabilities":{"tools":{}},"instructions":INSTRUCTIONS})
            }
            "ping" => json!({}),
            "tools/list" => {
                if params.get("cursor").is_some() {
                    return Err(Fault::params("No additional pages of tools"));
                }
                json!({"tools":specs(modern)})
            }
            "tools/call" => {
                let tool = params["name"].as_str().ok_or_else(|| Fault::params("Missing tool name"))?;
                let mut args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let args = args.as_object_mut().ok_or_else(|| Fault::params("arguments must be an object"))?;
                if !matches!(tool, "open_workspace" | "close_workspace")
                    && !ysm_agent::specs().iter().any(|s| s["name"] == tool)
                {
                    return Err(Fault::params(format!("Unknown tool {tool}.")));
                }
                let handle = args.remove("workspace");
                let result = self.call(tool, handle.as_ref(), json!(args), modern);
                let structured = modern || self.legacy.as_deref().is_some_and(|v| v >= "2025-06-18");
                tool_result(result, structured, modern)
            }
            _ => return Err(Fault::new(-32601, "Method not found")),
        };
        if modern {
            result["resultType"] = json!("complete");
            result["_meta"] = json!({(INFO_KEY):info()});
        }
        Ok(result)
    }

    fn call(&mut self, tool: &str, handle: Option<&Value>, args: Value, modern: bool) -> Result<Value, String> {
        self.workspaces.retain(|_, (last, _)| last.elapsed() < IDLE);
        if tool == "open_workspace" {
            if handle.is_some() || args != json!({}) {
                return Err("open_workspace takes no arguments.".into());
            }
            if self.workspaces.len() >= MAX_WORKSPACES {
                return Err("Close an idle workspace before opening another.".into());
            }
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| "Cannot allocate a workspace ID.")?;
            let id = format!("{:032x}", u128::from_be_bytes(bytes));
            self.workspaces.insert(id.clone(), (Instant::now(), self.backend.open()?));
            return Ok(json!({"workspace":id}));
        }
        if let Some(handle) = handle {
            let id = handle.as_str().ok_or("workspace must be the string returned by open_workspace.")?;
            let (last, ws) = self.workspaces.get_mut(id).ok_or("Unknown or expired workspace. Call open_workspace.")?;
            *last = Instant::now();
            if tool == "close_workspace" {
                if args != json!({}) {
                    return Err("close_workspace only accepts workspace.".into());
                }
                self.workspaces.remove(id);
                return Ok(json!({"closed":true}));
            }
            return ws.call(tool, &args);
        }
        if modern || tool == "close_workspace" {
            return Err("Call open_workspace and pass its workspace handle in the tool arguments.".into());
        }
        if self.implicit.is_none() {
            self.implicit = Some(self.backend.open()?);
        }
        self.implicit.as_mut().ok_or("Workspace unavailable.")?.call(tool, &args)
    }
}

fn envelope(message: &Value) -> Result<(&str, Option<&Value>, &Value), ()> {
    if message["jsonrpc"] != "2.0"
        || !message.is_object()
        || message.get("result").is_some()
        || message.get("error").is_some()
    {
        return Err(());
    }
    let method = message["method"].as_str().ok_or(())?;
    let id = message.get("id");
    if id.is_some_and(|v| !valid_id(v)) {
        return Err(());
    }
    Ok((method, id, &message["params"]))
}

fn specs(modern: bool) -> Vec<Value> {
    let mut specs = ysm_agent::specs();
    let handle = json!({"type":"string","description":"Opaque handle returned by open_workspace."});
    for s in &mut specs {
        s["inputSchema"]["properties"]["workspace"] = handle.clone();
        if modern {
            if !s["inputSchema"]["required"].is_array() {
                s["inputSchema"]["required"] = json!([]);
            }
            if let Some(fields) = s["inputSchema"]["required"].as_array_mut() {
                fields.push(json!("workspace"));
            }
        }
    }
    specs.extend([
        json!({"name":"open_workspace","description":"Open an isolated editing workspace. Pass its handle on later calls. It expires on process exit or after 30 minutes idle.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        json!({"name":"close_workspace","description":"Release an explicit workspace and its unsaved draft.","inputSchema":{"type":"object","properties":{"workspace":handle},"required":["workspace"],"additionalProperties":false}})
    ]);
    for tool in &mut specs {
        tool["annotations"] = match tool["name"].as_str().unwrap_or_default() {
            "find_summons" | "inspect_summon" | "search_skills" | "inspect_skills" | "inspect_selection"
            | "describe_operation" | "workspace_info" | "preview_proposal" | "review_changes" | "export_sql"
            | "export_icon" => json!({"readOnlyHint":true, "openWorldHint":false}),
            "open_workspace" | "answer_review" => json!({"readOnlyHint":false, "destructiveHint":false,
                "idempotentHint":false, "openWorldHint":false}),
            "select_target" => json!({"readOnlyHint":false, "destructiveHint":false,
                "idempotentHint":true, "openWorldHint":false}),
            // Replacing, discarding or closing can discard private editing state. Repeating does not discard anything else.
            "stage_proposal" | "discard_changes" | "close_workspace" => json!({"readOnlyHint":false,
                "destructiveHint":true, "idempotentHint":true, "openWorldHint":false}),
            "commit_changes" => json!({"readOnlyHint":false, "destructiveHint":true,
                "idempotentHint":false, "openWorldHint":false}),
            _ => json!({}),
        };
    }
    specs
}

fn tool_result(result: Result<Value, String>, structured: bool, modern: bool) -> Value {
    match result {
        Ok(value) => {
            let value = if !modern && !value.is_object() { json!({"value":value}) } else { value };
            let mut result = json!({"content":[{"type":"text","text":value.to_string()}],"isError":false});
            if structured {
                result["structuredContent"] = value;
            }
            result
        }
        Err(message) => json!({"content":[{"type":"text","text":message}],"isError":true}),
    }
}
