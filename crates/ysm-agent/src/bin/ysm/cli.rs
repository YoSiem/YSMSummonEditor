use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Backend, Workspace, commit_warning, mcp, output};

const HELP: &str = r#"ysm — local summon editor for agents

Usage: ysm [--demo | --settings FILE] COMMAND [ARGUMENTS]

  tools [TOOL]                     List tools or show one JSON input schema
  list [TEXT] [--offset N] [--limit N]  Page through the summon catalog
  inspect ID [ID ...]              Inspect up to four summons
  skills TEXT                      Find skill donors by name or ID
  skill ID [ID ...]                Inspect up to six skill records
  call TOOL [JSON | @FILE | -]     Call any workspace tool (default arguments {})
  preview DRAFT                    Stage a draft privately and review its changes
  export DRAFT [--out FILE]        Render reviewed SQL; stdout by default
  icon DRAFT --out NEW.png         Render draft pixel art as a 64×64 client PNG
  apply DRAFT --token TOKEN        Commit and read back the exact reviewed draft
  verify TOOL ARGS POINTER VALUE   Check a JSON Pointer in a fresh read-only result
  session                          Exchange JSON Lines with one persistent workspace
  batch FILE                       Run a JSON array of calls in one workspace
  mcp                              Serve MCP over stdin/stdout
  --help | --version

DRAFT is a UTF-8 draft file or - for stdin. Reuse the file across invocations.
Demo draft:
  {"version":1,"summon_id":1013,"stage":3,"slot":1,"title":"Raise strength",
   "operations":[{"op":"balance_stats","summon_id":1013,"base":{"str":75}}]}
Use ysm call workspace_info for the operation grammar and configured target.
preview/export/apply accept repeated --answer clone|in_place|continue in review
order. preview returns the next question or a ready token. export also accepts
--dialect mariadb|sqlserver. Only the explicit apply or commit_changes tool
writes to the database. --demo keeps changes in memory until the process exits.

session and batch input: {"tool":"inspect_summon","arguments":{"summon_ids":[1013]}}
An optional id is echoed by session. Each session line receives one JSON reply.
A batch stops at its first failure. A session continues after individual errors.
Use select_target, stage_proposal, review_changes, answer_review, export_sql and
commit_changes within the same session. Send EOF to close it.

Examples:
  ysm --demo list Sprite
  ysm --demo skill 40005
  ysm --demo tools stage_proposal
  ysm --demo preview draft.json
  ysm --demo export draft.json --answer clone --out change.sql
  ysm --settings settings.json mcp
"#;

fn string(arg: &OsStr) -> Result<&str, String> {
    arg.to_str().ok_or_else(|| "Command names and JSON must be UTF-8.".into())
}

fn next(args: &mut VecDeque<OsString>, name: &str) -> Result<OsString, String> {
    args.pop_front().ok_or_else(|| format!("Missing {name}. Run ysm --help."))
}

fn no_more(args: &VecDeque<OsString>) -> Result<(), String> {
    if args.is_empty() { Ok(()) } else { Err("Unexpected extra arguments. Run ysm --help.".into()) }
}

fn parse_json(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
        .map_err(|e| format!("Invalid UTF-8 JSON at line {}, column {}.", e.line(), e.column()))
}

fn file_json(path: &OsStr) -> Result<Value, String> {
    let mut data = Vec::new();
    if path == "-" {
        io::stdin().read_to_end(&mut data).map_err(|e| format!("Cannot read stdin: {e}"))?;
    } else {
        data = std::fs::read(path).map_err(|e| format!("Cannot read {}: {e}", Path::new(path).display()))?;
    }
    parse_json(&data)
}

fn value_arg(arg: &OsStr) -> Result<Value, String> {
    if arg == "-" {
        return file_json(arg);
    }
    let s = string(arg)?;
    if let Some(path) = s.strip_prefix('@') { file_json(OsStr::new(path)) } else { parse_json(s.as_bytes()) }
}

fn ids(args: &mut VecDeque<OsString>, max: usize) -> Result<Vec<i32>, String> {
    if args.is_empty() || args.len() > max {
        return Err(format!("Supply between 1 and {max} positive IDs."));
    }
    args.drain(..)
        .map(|s| {
            string(&s)?.parse::<i32>().ok().filter(|id| *id > 0).ok_or_else(|| "IDs must be positive integers.".into())
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    tool: String,
    #[serde(default = "empty")]
    arguments: Value,
    id: Option<Value>,
}

fn empty() -> Value {
    json!({})
}
fn decode_call(v: Value) -> Result<Call, String> {
    serde_json::from_value(v).map_err(|_| "Expected {tool, arguments?, id?}.".into())
}

fn session(ws: &mut Workspace) -> Result<(), String> {
    let mut stdout = io::stdout().lock();
    let stdin = io::stdin();
    for line in stdin.lock().split(b'\n') {
        let line = line.map_err(|e| e.to_string())?;
        let command = parse_json(&line).and_then(decode_call);
        let id = command.as_ref().ok().and_then(|c| c.id.clone());
        let result = command.and_then(|c| ws.call(&c.tool, &c.arguments));
        let mut reply = match result {
            Ok(r) => call_reply(r),
            Err(e) => json!({"ok":false,"error":e}),
        };
        if let Some(id) = id {
            reply["id"] = id;
        }
        output(&mut stdout, &reply).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let directory = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut out = tempfile::NamedTempFile::new_in(directory).map_err(|e| format!("Cannot create export file: {e}"))?;
    out.write_all(bytes).map_err(|e| format!("Writing {} failed: {e}", path.display()))?;
    out.persist_noclobber(path).map_err(|e| format!("Cannot export to {}: {}", path.display(), e.error))?;
    Ok(())
}

fn call_reply(result: Value) -> Value {
    match commit_warning(&result) {
        Some(warning) => json!({"ok":false,"committed":true,"warning":warning,"result":result}),
        None => json!({"ok":true,"result":result}),
    }
}

fn read_draft(path: &OsStr) -> Result<ysm_agent::DraftFile, String> {
    serde_json::from_value(file_json(path)?).map_err(|e| format!("Invalid draft: {e}"))
}

fn draft_command(backend: &Backend, cmd: &str, args: &mut VecDeque<OsString>) -> Result<Option<Value>, String> {
    let source = next(args, "draft file")?;
    let draft = read_draft(&source)?;
    let mut answers = Vec::new();
    let mut token = None;
    let mut dialect = None;
    let mut path = None;
    while let Some(arg) = args.pop_front() {
        match string(&arg)? {
            "--answer" => answers.push(string(&next(args, "review answer")?)?.to_owned()),
            "--token" if cmd == "apply" && token.is_none() => {
                token = Some(string(&next(args, "review token")?)?.to_owned())
            }
            "--dialect" if cmd == "export" && dialect.is_none() => {
                dialect = Some(string(&next(args, "SQL dialect")?)?.to_owned())
            }
            "--out" if cmd == "export" && path.is_none() => path = Some(PathBuf::from(next(args, "SQL output file")?)),
            _ => return Err(format!("Invalid option for {cmd}. Run ysm --help.")),
        }
    }
    let asset = if draft.icon.is_some() {
        let (name, _) = draft.icon_png()?;
        Some(json!({"filename":name,"export_argv":["ysm","icon",source.to_string_lossy(),"--out",name],
            "installation":"Export this PNG using the specified filename and include it in your client asset deployment."}))
    } else {
        None
    };
    if draft.operations.is_empty()
        && let Some(asset) = &asset
    {
        if cmd == "preview" {
            return Ok(Some(json!({"status":"asset_only","client_icon":asset})));
        }
        return Err("This draft contains only client artwork. Use ysm icon DRAFT --out NEW.png.".into());
    }
    if cmd == "apply" && token.is_none() {
        return Err("apply requires --token from a ready preview.".into());
    }
    let mut ws = backend.open()?;
    ws.call("stage_proposal", &json!({"draft":draft}))?;
    let mut review = ws.call("review_changes", &empty())?;
    for answer in answers {
        if review["status"] != "question" {
            return Err("Extra --answer after review was complete.".into());
        }
        review = ws.call("answer_review", &json!({"token":review["token"],"answer":answer}))?;
    }
    if cmd == "preview" {
        if let Some(asset) = asset {
            review["client_icon"] = asset;
        }
        return Ok(Some(review));
    }
    if review["status"] != "ready" {
        return Err(format!("Review needs another --answer: {}", review["question"]));
    }
    if cmd == "apply" {
        if review["token"].as_str() != token.as_deref() {
            return Err("Review token changed. Preview this draft and its decisions again.".into());
        }
        let mut result = ws.call("commit_changes", &json!({"token":token}))?;
        if let Some(asset) = asset {
            result["client_icon"] = asset;
        }
        return Ok(Some(result));
    }
    let mut options = json!({"token":review["token"]});
    if let Some(dialect) = dialect {
        options["dialect"] = json!(dialect);
    }
    let result = ws.call("export_sql", &options)?;
    let sql = result["sql"].as_str().ok_or("No SQL script in export response.")?;
    if let Some(path) = path {
        write_new(&path, sql.as_bytes())?;
        Ok(Some(json!({"file":path.to_string_lossy(),"dialect":result["dialect"],"token":review["token"]})))
    } else {
        io::stdout().lock().write_all(sql.as_bytes()).map_err(|e| e.to_string())?;
        Ok(None)
    }
}

pub(super) fn run(args: Vec<OsString>) -> Result<(), String> {
    let mut args: VecDeque<_> = args.into();
    let mut backend = Backend::default();
    while let Some(arg) = args.front() {
        match string(arg)? {
            "--demo" if !backend.demo && backend.settings.is_none() => {
                args.pop_front();
                backend.demo = true;
            }
            "--settings" if !backend.demo && backend.settings.is_none() => {
                args.pop_front();
                backend.settings = Some(next(&mut args, "settings file")?.into());
            }
            _ => break,
        }
    }
    let cmd = args.pop_front().unwrap_or_else(|| "--help".into());
    let cmd = string(&cmd)?;
    let result = match cmd {
        "-h" | "--help" | "help" => {
            no_more(&args)?;
            print!("{HELP}");
            return Ok(());
        }
        "-V" | "--version" => {
            no_more(&args)?;
            println!("ysm {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "tools" => {
            let specs = ysm_agent::specs();
            if let Some(name) = args.pop_front() {
                no_more(&args)?;
                specs.into_iter().find(|s| s["name"].as_str() == name.to_str()).ok_or("Unknown tool. Run ysm tools.")?
            } else {
                json!(specs)
            }
        }
        "mcp" => {
            no_more(&args)?;
            return mcp::serve(backend);
        }
        "icon" => {
            let draft = read_draft(&next(&mut args, "draft file")?)?;
            if next(&mut args, "--out NEW.png")? != "--out" {
                return Err("Use ysm icon DRAFT --out NEW.png.".into());
            }
            let path = PathBuf::from(next(&mut args, "PNG output file")?);
            no_more(&args)?;
            let (name, bytes) = draft.icon_png()?;
            write_new(&path, &bytes)?;
            json!({"file":path.to_string_lossy(),"client_filename":name,"mime_type":"image/png","bytes":bytes.len()})
        }
        "session" => {
            no_more(&args)?;
            return session(&mut backend.open()?);
        }
        "batch" => {
            let records = file_json(&next(&mut args, "batch file")?)?;
            no_more(&args)?;
            let calls = records.as_array().ok_or("Batch must be a JSON array of calls.")?;
            let mut ws = backend.open()?;
            let mut stdout = io::stdout().lock();
            for (index, call) in calls.iter().enumerate() {
                let c = decode_call(call.clone())?;
                let value = ws
                    .call(&c.tool, &c.arguments)
                    .map_err(|e| format!("Batch call {} ({}): {e}", index + 1, c.tool))?;
                let mut reply = call_reply(value);
                reply["index"] = json!(index);
                reply["id"] = json!(c.id);
                output(&mut stdout, &reply).map_err(|e| e.to_string())?;
                if let Some(warning) = reply["warning"].as_str() {
                    return Err(warning.to_owned());
                }
            }
            return Ok(());
        }
        "preview" | "export" | "apply" => {
            let Some(value) = draft_command(&backend, cmd, &mut args)? else { return Ok(()) };
            value
        }
        "call" => {
            let name = next(&mut args, "tool name")?;
            let params = args.pop_front().map(|s| value_arg(&s)).transpose()?.unwrap_or_else(empty);
            no_more(&args)?;
            backend.open()?.call(string(&name)?, &params)?
        }
        "list" => {
            let mut search = json!({"scope":"catalog","offset":0,"limit":12});
            while let Some(arg) = args.pop_front() {
                match string(&arg)? {
                    flag @ ("--offset" | "--limit") => {
                        let n = next(&mut args, "page value")?;
                        let n =
                            string(&n)?.parse::<usize>().map_err(|_| format!("{flag} needs a nonnegative integer."))?;
                        if flag == "--limit" && !(1..=12).contains(&n) {
                            return Err("Page size must be 1–12.".into());
                        }
                        search[&flag[2..]] = json!(n);
                    }
                    text if !text.starts_with("--") && search.get("query").is_none() => search["query"] = json!(text),
                    _ => return Err("Use ysm list [TEXT] [--offset N] [--limit 1..12].".into()),
                }
            }
            backend.open()?.call("find_summons", &search)?
        }
        "skills" => {
            let query = next(&mut args, "skill query")?;
            no_more(&args)?;
            backend.open()?.call("search_skills", &json!({"query":string(&query)?}))?
        }
        "inspect" => backend.open()?.call("inspect_summon", &json!({"summon_ids":ids(&mut args,4)?}))?,
        "skill" => backend.open()?.call("inspect_skills", &json!({"skill_ids":ids(&mut args,6)?}))?,
        "verify" => {
            let name = next(&mut args, "read tool name")?;
            let name = string(&name)?;
            if !matches!(name, "inspect_summon" | "inspect_skills" | "find_summons" | "search_skills") {
                return Err("verify requires a read-only research tool.".into());
            }
            let params = value_arg(&next(&mut args, "tool arguments")?)?;
            let pointer = next(&mut args, "JSON Pointer")?;
            let pointer = string(&pointer)?;
            let expected = value_arg(&next(&mut args, "expected JSON value")?)?;
            no_more(&args)?;
            let result = backend.open()?.call(name, &params)?;
            let actual = result.pointer(pointer).ok_or_else(|| format!("No value at JSON Pointer {pointer:?}."))?;
            if actual != &expected {
                return Err(format!("Verification failed at {pointer:?}: expected {expected}, found {actual}."));
            }
            json!({"verified":true,"pointer":pointer,"value":actual})
        }
        _ => return Err(format!("Unknown command {cmd:?}. Run ysm --help.")),
    };
    output(io::stdout().lock(), &result).map_err(|e| e.to_string())?;
    if let Some(warning) = commit_warning(&result) {
        return Err(warning.to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn committed_warning_preserves_the_receipt_and_signals_a_batch_stop() {
        let receipt = json!({"status":"committed","verified":false,"verification":{"read_error":"offline"}});
        let reply = call_reply(receipt.clone());
        assert_eq!(reply["committed"], true);
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["result"], receipt);
        assert!(reply["warning"].is_string());
        let ok = call_reply(json!({"status":"committed","verified":true,"reload_error":null}));
        assert_eq!(ok["ok"], true);
        assert!(ok.get("warning").is_none());
    }
}
