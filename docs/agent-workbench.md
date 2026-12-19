# Agent workbench

The desktop agent, console and MCP server share the domain editor and database repositories. A version 1 draft carries the target form and slot, ordered operations, optional icon and expected outcomes between them.

## Desktop

Select a summon, evolution and tree. Open the assistant and choose **Discuss** for a conversation or **Agent** to run an objective. The default model is GPT-6.2 Sol with the ChatGPT account in Settings. A native Codex thread carries the chat across messages and task phases. **New chat** starts a fresh thread.

[See a resumed task with its verification and before/after values](screenshots/agent-task-review.png).

**Run task** lets the agent plan, research records, edit its private working copy and test the result. The activity view shows tool reads, draft revisions and verification results. Each accepted edit invalidates the previous revision's checks. A verified edit opens the review with its inline skill tooltips. **Stage proposal** adds the result to your edit session. **Save** opens the normal shared-data and database or SQL review.

**Stop** interrupts the active turn. Use the chat menu's **Resume last task** on the same database, form and slot to recover a checkpoint after a stop, interrupted connection or application restart. In the same chat, answering a paused task in **Agent** mode continues that task. After a restart, enter any new decision in the composer and choose **Resume last task**. Recovered drafts are checked against current source values. Checkpoints are separate for each run under the editor's local `agent-tasks` folder. ChatGPT thread history lives with the open chat.

Use **Export draft** in review to create a portable JSON file. To open a draft directly in a fresh desktop editor from the workspace root, run the following command. It resolves the exact form and slot and opens the review.

```powershell
.\target\release\ysm-summon-editor.exe --demo --draft .\examples\assistant\demo-ember-trial.ysm.json
```

**Import draft…** in the chat menu reopens a file from the CLI or another editor session. Review its target and checks before staging it.

## Console

Build both binaries from the workspace root.

```powershell
cargo build --release --locked --workspace
$ysm = (Resolve-Path .\target\release\ysm.exe).Path
& $ysm --help
& $ysm --demo tools
& $ysm --demo call describe_operation '{"op":"assign_skill"}'
& $ysm --demo inspect 1013
```

The CLI and MCP server execute typed editor operations locally. They can run without a model or a ChatGPT login. When an external Codex agent calls MCP, its own configuration and usage accounting apply. The desktop ChatGPT usage tab counts requests made by the desktop assistant.

The demo has session-local data. The default backend reads the same database settings as the editor. `--settings FILE` selects another settings file. Place global options before the command. Keep connection credentials in settings and out of prompts and command arguments.

The included example was exported from a desktop agent run against **Inferno Seraph 1013 in demo**. It creates Ember Trial, assigns ranks 1–5 with a 19-second cooldown, and transfers four points from VIT to STR while preserving the base-stat sum of 350.

```powershell
$draft = '.\examples\assistant\demo-ember-trial.ysm.json'
$review = & $ysm --demo preview $draft | ConvertFrom-Json
$review.changes
& $ysm --demo export $draft --out .\ember-trial.sql
& $ysm --demo apply $draft --token $review.token
```

For a shell that rewrites quoted JSON, pass UTF-8 arguments in a file with `@FILE` or pipe JSON into `ysm call TOOL -`.

For a shared-resource question, inspect the references and repeat the command with the chosen `--answer`. The order of answers matters. The CLI recreates the review in each process. Exporting a file preserves an existing destination. A draft with artwork can also produce a client asset using `ysm icon DRAFT --out NEW.png`.

For a series of calls to the same repository and edit session, run `ysm --demo session`. Write one JSON object per line, then read one JSON reply per line. A batch takes a JSON array containing the same objects. For example, these two lines select a form and inspect its staged stat data.

```jsonl
{"id":1,"tool":"select_target","arguments":{"summon_id":1013,"stage":3,"slot":1}}
{"id":2,"tool":"inspect_selection","arguments":{"section":"stats"}}
```

A one-shot read assertion is also available for scripts.

```powershell
& $ysm --demo verify inspect_summon '{"summon_ids":[1013]}' /summons/0/id 1013
```

## MCP

A trusted Codex project can use the project registration directly. Run `codex mcp get ysm --json` from the workspace to inspect it. The server starts on demand through Cargo. To use the compiled binary in a different Codex project or MCP host, configure a stdio server with the absolute executable path. This example adds a **demo** registration to a Codex installation when run by its owner.

```powershell
codex mcp add ysm-demo -- $ysm --demo mcp
```

After connecting the demo server, a natural-language task for Codex is to use YSM tools to move four points from VIT to STR on demo summon 1013, verify the resulting STR, VIT and unchanged total, and return the draft for review. The host controls MCP approvals. Read and preview tools suffice for this task.

For hosts that take JSON configuration, replace the example path with your actual release directory.

```json
{
  "mcpServers": {
    "ysm-demo": {
      "command": "D:/YSMSummonEditor/target/release/ysm.exe",
      "args": ["--demo", "mcp"]
    }
  }
}
```

The server uses stdin/stdout for JSON-RPC. It supports initialize-based clients and the 2026-07-28 per-request protocol. Discover the current tool schemas with `tools/list`. `workspace_info.agent_guide` also supplies the agent instructions to clients working outside this source tree. `open_workspace` provides an isolated workspace handle to pass as `arguments.workspace` on subsequent calls. `close_workspace` releases it. Modern clients use explicit workspace handles. An initialized legacy client can also work in its implicit workspace.

A typical agent sequence is `open_workspace`, `workspace_info`, `find_summons`, `select_target`, `inspect_selection`, donor lookup, `preview_proposal`, `stage_proposal`, and `review_changes`. Answer shared-data questions until the review is ready. Then use `export_sql` or the authorized `commit_changes`. On commit, inspect `status`, `verified` and `verification` to distinguish successful persistence from a failed check. `export_icon` returns the PNG separately when needed. A portable draft survives closing the workspace. Save it if work must continue in another process.

[Agent instructions](../AGENTS.md) · [MCP transport specification](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) · [MCP version negotiation](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)
