# Working with summon data

Use the YSM tools when a task involves Rappelz summons, skills, trees, random groups or growth. They understand the active database schema and the editor's save rules. The project registers the `ysm` stdio MCP server in `.codex/config.toml`. External agents can also run the `ysm` console executable.

## Establish the target

1. Call `workspace_info` and confirm the target and database engine. For a disposable practice run, launch the server or CLI with `--demo`. Inspect `tools/list` or `ysm tools` to discover available operations.
2. Use `find_summons` and `inspect_summon` to resolve names to real resource IDs. Read the selected evolution stage and tree slot. For changes to existing rows, `select_target` followed by `inspect_selection` returns the current row UIDs. Selected form and slot are part of the draft.
3. Inspect relevant examples with `search_skills` and `inspect_skills`. A new Unity should be grounded in two comparable Unity records and their states when available. For a weak summon, compare its kit and growth with real peers. Consider a new signature skill that addresses the missing gameplay function. Honour a request for stats-only tuning.

## Work through the task

- Break a multi-part brief into observable outcomes. Use returned IDs and typed columns. `describe_operation` gives the operation schema generated from the Rust parser. `workspace_info` explains effect, group, tree and creation conventions.
- Build one versioned draft with the complete ordered operation list. Create a new skill before assigning it. A new soul group needs all candidates and a carrier row. Creature level, job level and skill ranks are separate fields. Attach a new summon's skills to its own trees.
- Call `preview_proposal` once with assertions omitted, inspect the materialized `facts` and before/after changes, then reissue the complete draft with assertions. An assertion has exactly the shape `{"path":"/stats/1013/base/str","equals":48}`. Paths are relative to `facts`. The sum for that form is `/stats/1013/total`. Use JSON Pointer assertions to check each requested outcome against the actual result. For example, test the new cooldown, assignment ranks, group members and conserved stat total. Derive expectations from the brief. Record any limits on what can be concluded from game data alone.
- Save the returned portable `draft` for handoff. It contains selectors for existing rows. Row UIDs are local to the session that created them. The desktop assistant can import the file on the matching form and slot.
- In **Agent** mode in the editor, use `plan_task`, read tools, `edit_draft`, `inspect_result`, `verify_draft` and `finish_task`. Keep working when an individual edit or assertion fails. Correct the underlying parameter or donor, then check the new revision. Use `ask_for_decision` when the user's answer is necessary. Keep discussion-only requests in **Discuss**.

## Review and save

`stage_proposal` places a private draft in the current workspace. `review_changes` returns a question or a ready token. For each question, inspect the affected summons and pass the selected answer with its question token to `answer_review`. Cloning keeps a shared row private to this edit. An in-place edit affects its other users.

Export SQL using the ready token when the requested deliverable is a script. Call `commit_changes` only for a database save the user has authorized. Use the exact ready token for the same target, draft and decisions. If the review becomes stale, read the current records, reconcile the changes and review again.

Read the commit result and its persisted-row verification. A successful commit followed by a failed readback needs investigation before another write. Report the affected IDs, checks and remaining client-asset work. For a generated icon, export its PNG and deliver it with the data.

[CLI and MCP examples](docs/agent-workbench.md)
