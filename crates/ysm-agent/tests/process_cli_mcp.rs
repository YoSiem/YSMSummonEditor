//! Exercise the shipped executable and its pipes, including an actual reviewed save in demo memory.
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

const YSM: &str = env!("CARGO_BIN_EXE_ysm");
const MODERN: &str = "2026-07-28";

fn cli(args: &[&str], stdin: &str) -> std::process::Output {
    let mut c = Command::new(YSM)
        .arg("--demo")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    c.wait_with_output().unwrap()
}

struct Rpc {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Rpc {
    fn spawn(args: &[&str]) -> Self {
        let mut child =
            Command::new(YSM).arg("--demo").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        Self { input: child.stdin.take(), output: BufReader::new(child.stdout.take().unwrap()), child }
    }
    fn send(&mut self, v: &Value) {
        let w = self.input.as_mut().unwrap();
        writeln!(w, "{v}").unwrap();
        w.flush().unwrap();
    }
    fn receive(&mut self) -> Value {
        let mut line = String::new();
        assert_ne!(self.output.read_line(&mut line).unwrap(), 0, "unexpected EOF");
        serde_json::from_str(&line).unwrap()
    }
    fn call(&mut self, v: Value) -> Value {
        self.send(&v);
        self.receive()
    }
    fn session(&mut self, name: &str, args: Value) -> Value {
        let r = self.call(json!({"id":"step","tool":name,"arguments":args}));
        assert_eq!(r["id"], "step");
        assert_eq!(r["ok"], true, "{r}");
        r["result"].clone()
    }
    fn modern(&mut self, method: &str, mut params: Value) -> Value {
        params["_meta"] =
            json!({"io.modelcontextprotocol/protocolVersion":MODERN,"io.modelcontextprotocol/clientCapabilities":{}});
        self.call(json!({"jsonrpc":"2.0","id":3,"method":method,"params":params}))
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn draft() -> Value {
    json!({"version":1,"summon_id":1013,"stage":3,"slot":1,"title":"Raise base strength","operations":[{"op":"balance_stats","summon_id":1013,"base":{"str":75}}]})
}

#[test]
fn cli_reads_bom_stdin_and_recreates_a_review_before_export_or_apply() {
    let input = format!("\u{feff}{}", draft());
    let report = cli(&["preview", "-"], &input);
    assert!(report.status.success(), "{:?}", report);
    let review: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(review["status"], "ready", "{review}");
    let sql = cli(&["export", "-"], &input);
    assert!(sql.status.success(), "{sql:?}");
    assert!(String::from_utf8(sql.stdout).unwrap().contains("StatResource"));
    assert!(!cli(&["apply", "-", "--token", "obsolete"], &input).status.success());
    let applied = cli(&["apply", "-", "--token", review["token"].as_str().unwrap()], &input);
    assert!(applied.status.success(), "{applied:?}");
    let r: Value = serde_json::from_slice(&applied.stdout).unwrap();
    assert_eq!(r["verified"], true, "{r}");
}

#[test]
fn session_preserves_the_staged_review_and_reports_each_error_as_json() {
    let mut ws = Rpc::spawn(&["session"]);
    ws.session("stage_proposal", json!({"draft":draft()}));
    let review = ws.session("review_changes", json!({}));
    let err = ws.call(json!({"tool":"commit_changes","arguments":{"token":"wrong"}}));
    assert_eq!(err["ok"], false);
    let result = ws.session("commit_changes", json!({"token":review["token"]}));
    assert_eq!(result["verified"], true, "{result}");
}

#[test]
fn mcp_supports_both_protocol_eras_and_explicit_isolated_workspaces() {
    let mut legacy = Rpc::spawn(&["mcp"]);
    let init = legacy.call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-11-25","clientInfo":{"name":"process-test","version":"1"},"capabilities":{}}}));
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    legacy.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let tools = legacy.call(json!({"jsonrpc":"2.0","method":"tools/list","id":"list"}));
    assert_eq!(tools["id"], "list");
    let listed = tools["result"]["tools"].as_array().unwrap();
    let hints = |name: &str| &listed.iter().find(|s| s["name"] == name).unwrap()["annotations"];
    for tool in ["find_summons", "inspect_skills", "preview_proposal", "export_sql", "export_icon"] {
        assert_eq!(hints(tool)["readOnlyHint"], true);
        assert_eq!(hints(tool)["openWorldHint"], false);
    }
    assert_eq!(hints("stage_proposal")["readOnlyHint"], false);
    assert_eq!(hints("discard_changes")["destructiveHint"], true);
    assert_eq!(hints("answer_review")["destructiveHint"], false);
    assert_eq!(hints("commit_changes")["idempotentHint"], false);
    assert_eq!(hints("commit_changes")["destructiveHint"], true);
    let value=legacy.call(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"inspect_skills","arguments":{"skill_ids":[40005]}}}));
    assert_eq!(value["result"]["isError"], false, "{value}");
    assert!(value["result"]["structuredContent"].to_string().contains("40005"));

    let mut m = Rpc::spawn(&["mcp"]);
    let discovery = m.modern("server/discover", json!({}));
    assert_eq!(discovery["result"]["supportedVersions"][0], MODERN);
    let open = |m: &mut Rpc| {
        m.modern("tools/call", json!({"name":"open_workspace"}))["result"]["structuredContent"]["workspace"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first = open(&mut m);
    let second = open(&mut m);
    assert_ne!(first, second);
    let call = |m: &mut Rpc, name: &str, args: Value| {
        m.modern("tools/call", json!({"name":name,"arguments":args}))["result"].clone()
    };
    assert_eq!(call(&mut m, "stage_proposal", json!({"workspace":first,"draft":draft()}))["isError"], false);
    assert_eq!(call(&mut m, "review_changes", json!({"workspace":first}))["structuredContent"]["status"], "ready");
    let other = call(&mut m, "review_changes", json!({"workspace":second}));
    assert_ne!(other["structuredContent"]["status"], "ready");
    assert_eq!(call(&mut m, "close_workspace", json!({"workspace":first}))["isError"], false);
    assert_eq!(call(&mut m, "review_changes", json!({"workspace":first}))["isError"], true);
    let unsupported=m.call(json!({"jsonrpc":"2.0","id":9,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2099-01-01"}}}));
    assert_eq!(unsupported["error"]["code"], -32022);
    let unknown = m.modern("tools/call", json!({"name":"undefined"}));
    assert_eq!(unknown["error"]["code"], -32602);
    let mut batches = Rpc::spawn(&["mcp"]);
    let init = batches.call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-03-26","clientInfo":{"name":"batch-test","version":"1"},"capabilities":{}}}));
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    batches.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let replies = batches.call(json!([
        {"jsonrpc":"2.0","method":"ping","id":2},{"jsonrpc":"2.0","method":"ping","id":3}
    ]));
    assert_eq!(replies[0]["id"], 2);
    assert_eq!(replies[1]["id"], 3);
}

#[test]
fn batch_and_verify_are_scriptable_and_file_export_preserves_existing_bytes() {
    let page = cli(&["list", "--limit", "2"], "");
    assert!(page.status.success(), "{page:?}");
    let page: Value = serde_json::from_slice(&page.stdout).unwrap();
    assert_eq!(page["next_offset"], 2);
    let second = cli(&["list", "--limit", "2", "--offset", "2"], "");
    let second: Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_ne!(page["summons"][0]["id"], second["summons"][0]["id"]);
    let query = r#"{"summon_ids":[1013]}"#;
    assert!(cli(&["verify", "inspect_summon", query, "/summons/0/id", "1013"], "").status.success());
    assert!(!cli(&["verify", "inspect_summon", query, "/summons/0/id", "1234"], "").status.success());
    let batch = cli(
        &["batch", "-"],
        &json!([
            {"tool":"stage_proposal","arguments":{"draft":draft()}},
            {"tool":"review_changes"}
        ])
        .to_string(),
    );
    assert!(batch.status.success(), "{batch:?}");
    let lines = String::from_utf8(batch.stdout).unwrap();
    assert_eq!(lines.lines().count(), 2);
    let last: Value = serde_json::from_str(lines.lines().last().unwrap()).unwrap();
    assert_eq!(last["result"]["status"], "ready");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reviewed Ω.sql");
    let path = path.to_str().unwrap();
    let args = ["export", "-", "--out", path, "--dialect", "mariadb"];
    let exported = cli(&args, &draft().to_string());
    assert!(exported.status.success(), "{exported:?}");
    let contents = std::fs::read(path).unwrap();
    assert!(String::from_utf8_lossy(&contents).contains("DELIMITER"));
    assert!(!cli(&args, &draft().to_string()).status.success());
    assert_eq!(contents, std::fs::read(path).unwrap());
}

#[test]
fn icon_exports_a_client_png_and_the_apply_result_identifies_the_client_asset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Żywioł Ω.png");
    let path = path.to_str().unwrap();
    let mut d = draft();
    d["icon"] = json!({"name":"ai_icon_ember","palette":["110022","fa0044"],"rows":vec!["0101010101010101";16]});
    let exported = cli(&["icon", "-", "--out", path], &d.to_string());
    assert!(exported.status.success(), "{exported:?}");
    let result: Value = serde_json::from_slice(&exported.stdout).unwrap();
    assert_eq!(result["client_filename"], "ai_icon_ember.png");
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&bytes[16..24], &[0, 0, 0, 64, 0, 0, 0, 64]);
    assert!(!cli(&["icon", "-", "--out", path], &d.to_string()).status.success());
    assert_eq!(bytes, std::fs::read(path).unwrap());
    let preview = cli(&["preview", "-"], &d.to_string());
    assert!(preview.status.success(), "{preview:?}");
    let review: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let applied = cli(&["apply", "-", "--token", review["token"].as_str().unwrap()], &d.to_string());
    assert!(applied.status.success(), "{applied:?}");
    let result: Value = serde_json::from_slice(&applied.stdout).unwrap();
    assert_eq!(result["client_icon"]["export_argv"], json!(["ysm", "icon", "-", "--out", "ai_icon_ember.png"]));
    d["operations"] = json!([]);
    assert_eq!(
        serde_json::from_slice::<Value>(&cli(&["preview", "-"], &d.to_string()).stdout).unwrap()["status"],
        "asset_only"
    );
}
