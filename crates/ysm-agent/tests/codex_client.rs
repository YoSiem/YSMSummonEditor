//! Optional interoperability smoke test against Codex's MCP implementation. No model turn is sent.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "requires codex app-server on PATH; uses transient configuration and an ephemeral thread"]
fn codex_discovers_ysm_and_calls_a_demo_tool() {
    let ysm = std::env::var("YSM_E2E_BINARY").unwrap_or_else(|_| env!("CARGO_BIN_EXE_ysm").into());
    let cfg = format!(
        "mcp_servers.ysm_probe={{command={},args=[\"--demo\",\"mcp\"],startup_timeout_sec=15}}",
        json!(ysm.replace('\\', "/"))
    );
    let mut codex = Process(
        Command::new(if cfg!(windows) { "codex.exe" } else { "codex" })
            .args(["app-server", "-c", &cfg])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start Codex app-server"),
    );
    let mut input = codex.0.stdin.take().unwrap();
    let stdout = codex.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line)
                && tx.send(v).is_err()
            {
                break;
            }
        }
    });
    let mut id = 0;
    let mut rpc = |method: &str, params: Value| {
        let notification = method == "initialized";
        id += 1;
        let mut request = json!({"method":method,"params":params});
        if !notification {
            request["id"] = json!(id);
        }
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        if notification {
            return Value::Null;
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let response =
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("Codex RPC timeout");
            if response["id"] != id {
                continue;
            }
            assert!(response.get("error").is_none(), "{method} failed (code {})", response["error"]["code"]);
            return response["result"].clone();
        }
    };
    rpc("initialize", json!({"clientInfo":{"name":"ysm-smoke","version":"1"},"capabilities":{"experimentalApi":true}}));
    rpc("initialized", json!({}));
    let inventory = rpc("mcpServerStatus/list", json!({"serverName":"ysm_probe"}));
    let server =
        inventory["data"].as_array().unwrap().iter().find(|s| s["name"] == "ysm_probe").expect("YSM inventory");
    assert_eq!(server["serverInfo"]["name"], "ysm");
    assert!(server["tools"].get("inspect_skills").is_some());
    let thread = rpc(
        "thread/start",
        json!({"cwd":env!("CARGO_MANIFEST_DIR"),"ephemeral":true,"sandbox":"read-only","approvalPolicy":"never"}),
    );
    let response = rpc(
        "mcpServer/tool/call",
        json!({"threadId":thread["thread"]["id"],"server":"ysm_probe","tool":"inspect_skills","arguments":{"skill_ids":[40005]}}),
    );
    assert_ne!(response["isError"], true);
    assert!(response["content"].to_string().contains("40005"));
}
