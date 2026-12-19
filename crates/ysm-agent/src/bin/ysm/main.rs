//! Local JSON command line and stdio MCP entry point.
mod cli;
mod mcp;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::{Value, json};
use ysm_agent::AgentWorkspace;
use ysm_data::{InMemoryRepository, SettingsStore, SqlRepository};

#[derive(Clone, Default)]
struct Backend {
    demo: bool,
    settings: Option<PathBuf>,
}

struct Workspace {
    core: AgentWorkspace,
    sensitive: Vec<String>,
}

impl Backend {
    fn open(&self) -> Result<Workspace, String> {
        if self.demo {
            return Ok(Workspace {
                core: AgentWorkspace::new(Box::new(InMemoryRepository::demo())),
                sensitive: Vec::new(),
            });
        }
        let store = self.settings.as_ref().map(SettingsStore::new).unwrap_or_else(SettingsStore::at_default_location);
        let settings = store
            .load()
            .map_err(|_| {
                format!(
                    "Cannot read editor settings at {}. Check the file and UTF-8 JSON format.",
                    store.path().display()
                )
            })?
            .database;
        if !settings.is_configured() {
            return Err(format!("Configure the database in {} or run ysm --demo.", store.path().display()));
        }
        let sensitive =
            [settings.password.clone(), settings.user_id.clone()].into_iter().filter(|s| !s.is_empty()).collect();
        let repo = SqlRepository::new(settings).map_err(|_| "Could not initialize the database runtime.".to_owned())?;
        Ok(Workspace { core: AgentWorkspace::new(Box::new(repo)), sensitive })
    }
}

impl Workspace {
    fn call(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        if !args.is_object() {
            return Err("Tool arguments must be a JSON object.".into());
        }
        let redact = |mut e: String| {
            for value in &self.sensitive {
                e = e.replace(value, "[redacted]");
            }
            e
        };
        let mut result = self.core.call(name, args).map_err(redact)?;
        if name == "workspace_info" {
            result["agent_guide"] =
                Value::String(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../AGENTS.md")).to_owned());
        }
        if name == "commit_changes" {
            for path in ["/verification/read_error", "/reload_error"] {
                if let Some(Value::String(message)) = result.pointer_mut(path) {
                    *message = redact(std::mem::take(message));
                }
            }
        }
        if let Some(warning) = commit_warning(&result) {
            result["warning"] = json!(warning);
        }
        Ok(result)
    }
}

fn commit_warning(receipt: &Value) -> Option<&'static str> {
    if receipt["status"] != "committed" {
        return None;
    }
    if receipt["verified"] == false {
        Some(
            "The transaction committed. Readback failed. Inspect the verification receipt before making further changes.",
        )
    } else if receipt["reload_error"].is_string() {
        Some("The transaction committed. Reload failed. Reopen the target and check the saved state.")
    } else {
        None
    }
}

fn output(mut to: impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut to, value)?;
    writeln!(to)?;
    to.flush()
}

fn main() -> ExitCode {
    match cli::run(std::env::args_os().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = output(io::stderr().lock(), &json!({"ok":false,"error":error}));
            ExitCode::FAILURE
        }
    }
}
