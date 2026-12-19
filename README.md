<div align="center">

<img src="assets/Heaven_logo1.png" alt="YSM Summon Editor" height="96">

# YSM Summon Editor

**A fast, native editor for Rappelz summon data: skill trees, skills, random skill groups and stat scaling.**

[![Release](https://img.shields.io/github/v/release/YoSiem/YSMSummonEditor?include_prereleases&label=release&color=3d7ab8)](https://github.com/YoSiem/YSMSummonEditor/releases)
![Platform](https://img.shields.io/badge/platform-Windows%20x64-5c728a)
![Built with](https://img.shields.io/badge/built%20with-Rust%20%2B%20egui-b7410e)
![Database](https://img.shields.io/badge/database-SQL%20Server%20%7C%20MariaDB-6b849f)
[![License](https://img.shields.io/badge/license-MIT-4a5f78)](LICENSE)

[Download](https://github.com/YoSiem/YSMSummonEditor/releases) · [Quick start](#quick-start) · [Features](#features) · [Build from source](#build-from-source)

</div>

![Main window](docs/screenshots/main.png)

YSM Summon Editor is a single executable with nothing to install. Every edit is staged first, reviewed before it is saved, and then either written to SQL Server or MariaDB in one transaction or exported as an executable `.sql` script for the selected engine.

> [!WARNING]
> **Alpha.** Back up your database and use **Save to `.sql`** to inspect the generated statements before saving to the database directly.

## Contents

- [Features](#features)
- [Screenshots](#screenshots)
- [Quick start](#quick-start)
- [Configuration](#configuration)
- [Saving changes](#saving-changes)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Build from source](#build-from-source)
- [Architecture](#architecture)
- [Development](#development)
- [Coming from the .NET editor](#coming-from-the-net-editor)
- [License](#license)

## Features

**Browse**

- One result per evolution chain, shown using its final form. Search by any stage's ID or name, or by card name. Riding-only summons can be included through the list filter.
- Selecting a summon opens its full evolution chain. Use the evolution tabs to switch between forms.
- Summon faces, skill icons and illustrations are read from your client dump folder (`png`, `jpg`, `bmp`, `webp`, `tga`, `dds`).

**Edit skill trees**

- All five tree slots of every evolution in one grid, edited in place with Tab and Enter.
- Add skills by name through a search picker instead of typing raw IDs.
- Duplicate and delete rows, with full **undo and redo**.
- An *Effective Skills* view merges the trees of an evolution by skill and level, and edits made there apply to every merged row.
- In-game skill tooltips resolve `StringResource` templates, effect formulas, and applied states. Tree tooltips use the row's skill level cap and show the preview stats used for the calculation.

**Edit skills, random groups and stats**

- Open **Skills** to edit a skill or create one from a template. Creation goes from **Choose effect** to **Configure** and **Review**, where you enter a new ID. When changing the effect, you can reset its parameters or keep the current values. The catalog includes unused effects. **Advanced** provides access to the original `SkillResource` fields.
- The live tooltip updates as you change values. Set a skill level, card enhancement, and character stats to check the result. **Skill settings** includes the name and tooltip string IDs inherited from a template, and the linked-state panel explains which state effects the skill applies.
- In either the skill tree or **Effective Skills**, click the chevron to see a group’s candidates under the row. Double-click a candidate to edit the skill, or click the dice to edit the group. The group editor includes search, a 15-skill limit and automatic sorting and `use_code`.
- In **Stats**, inspect points at any level and use the legend to toggle individual stats. Clicking or dragging across the chart updates the calculator to the form at that level.
- **Tune Stage 3** compares **Gentle**, **Balanced** and **Strong** over levels 150–200. Each preset uses the summon’s base stats and earlier growth to suggest values for zero rates. Choose a preset to preview it, then click **Apply** to stage it for the normal save review.
- The MariaDB chart follows AurumisRZ’s evolution chain up to level 200, with transitions at the first eligible levels. Each form uses its own base stats and bonus. Enhance scales base stats before the level bonus is added.

**Summon assistant (optional)**

The chat icon beside **Settings** opens the [assistant window](docs/screenshots/assistant.png). Sign in through **Settings → ChatGPT**. Select a summon and an evolution, then send a message. The same settings tab shows the input, cached input and output tokens reported for requests made by this editor. The assistant uses the OpenAI Codex CLI with your ChatGPT plan. Install a current native Codex CLI on PATH or use a supported ChatGPT/Codex desktop installation. This module requires a plan with Codex access.

The default model is **GPT-6.2 Sol**. **Discuss** streams design conversations and inline prototypes. **Agent → Run task** works through a plan, inspects records, edits a private workspace and tests the materialized result. The agent continues unfinished work on the same Codex thread, can stop for a decision, and can recover a checkpoint after an interruption. Review verified operations before choosing **Stage proposal** and **Save**.

Each conversation starts with the selected evolution chain, staged values and skill examples. For an underperforming pet the assistant can find peers by form, rarity and role, inspect their growth and trees, and search real skill mechanics for a new signature ability. It can expand the current selection, including unsaved edits, when it needs individual rows or templates. Requests for Unity skills include two existing examples when available.

Concrete designs appear [directly in the conversation](docs/screenshots/assistant-skill-preview.png). Hover a temporary skill's icon or name for its in-game tooltip and use the rank slider to compare values. Skill edits show the current and proposed versions at the same rank. Stat and growth proposals show the actual values before and after. Earlier proposals stay with their messages. **Prepare changes** reviews the previewed operations with their original donor data. Closing the chat window keeps the conversation until you choose **New chat** or exit the editor.

The assistant can edit or create skills, build random groups, tune stats, and create a standalone summon with its own card and skill trees from a selected donor. It can draw a pixel-art skill icon. **Stage proposal** adds the validated operations to your session as one undo step. When the proposal includes artwork, staging also writes a new PNG in the configured dump folder. Database changes go through the usual **Save** review. Distributing the new resources and icon to game clients is a separate step.

The [assistant examples](examples/assistant) contain the numbered MariaDB change scripts exported during an in-app ChatGPT session and its generated skill icon. The scripts use IDs allocated against the same Arcadia snapshot. They are intended to be reviewed in numeric order.

**Console and MCP**

The `ysm` console binary exposes search, inspection, versioned drafts, assertions, SQL and PNG export, transactional commits and persisted-row verification. `ysm mcp` exposes the same workspace over stdio. The repository includes a project-local Codex registration. The GUI imports and exports the same drafts used by external agents.

[CLI and MCP guide](docs/agent-workbench.md) · [Instructions for agents](AGENTS.md) · [Demo draft exported by the desktop agent](examples/assistant/demo-ember-trial.ysm.json)

**Save safely**

- Nothing touches the database until you review the complete list of changes.
- Data shared with other summons is detected before saving, and you choose between cloning it for the edited summon or editing it in place for everyone.
- Preview syntax-highlighted SQL, save directly to SQL Server or MariaDB in a single transaction, or export a script for the selected engine.
- Unsaved changes are protected when you switch summons or close the window.

## Screenshots

| | |
|---|---|
| **Evolution chart** | **Stage 3 tuning** |
| ![Stat chart with three evolution stages and vertical transitions at levels 50 and 100](docs/screenshots/stat-scaling.png) | ![Comparison of Gentle, Balanced and Strong gains from levels 150 to 200](docs/screenshots/stage3-tuning.png) |
| **Inline random groups** | **Random group editor** |
| ![Random group candidates expanded in the skill tree and Effective Skills](docs/screenshots/inline-groups.png) | ![Existing candidates beside the searchable skill list](docs/screenshots/random-group.png) |
| **Skill editor** | **Skill picker** |
| ![Typed skill fields in the skill editor](docs/screenshots/skill-editor.png) | ![Searchable skill picker for adding tree rows](docs/screenshots/skill-picker.png) |
| **Shared data prompt** | **Save review** |
| ![Prompt to clone a shared skill tree or edit it in place](docs/screenshots/shared-data.png) | ![Review of changes with before and after values](docs/screenshots/save-review.png) |

**SQL preview** shows the script for the selected database engine with syntax highlighting and a **Copy SQL** button.

![Syntax-highlighted MariaDB change script](docs/screenshots/sql-preview.png)

Captured with AurumisRZ data and client assets. Connection details are cropped out.

## Quick start

1. Download `ysm-summon-editor.exe` from the [latest release](https://github.com/YoSiem/YSMSummonEditor/releases) and run it. No runtime is required.
2. Open **Settings**, choose **SQL Server** or **MariaDB**, enter the connection details and press **Test connection**. The database must have the five-slot summon skill-tree schema.
3. Point **Client dump folder** at your extracted client files to get icons and illustrations.
4. Pick a summon from the list and start editing.

Windows may show a SmartScreen prompt on first launch because the executable is not code-signed.

### Try it without a database

```powershell
ysm-summon-editor.exe --demo
```

Demo mode runs on built-in sample data held in memory. Every feature works, including saving, and nothing is written anywhere.

## Configuration

Settings are stored in `%LOCALAPPDATA%\YSMSummonEditor\settings.json` and are edited in **Settings**. The database password is kept there in plain text.

| Setting | Notes |
|---|---|
| Server, port, database, user, password | Database authentication over TCP. The default ports are `1433` for SQL Server and `3306` for MariaDB. |
| Trust server certificate | Accepts the server certificate without validating it. The MariaDB connection uses TLS. |
| Client dump folder | Scanned recursively for images. Defaults to `%USERPROFILE%\Desktop\Dump`, created on first run. |

### Bootstrap from `.env.local`

When no database is configured yet, a SQL Server connection can be read from a `.env.local` file in the working directory, the executable's directory or any parent of either:

```env
YSM_DB_CONNECTION_STRING=Server=127.0.0.1,1433;Database=YourDb;User Id=YourUser;Password=YourPass;TrustServerCertificate=True;Encrypt=False
```

[`.env.local.template`](.env.local.template) is a starting point. `.env.local` itself is ignored by git.

## Saving changes

Edits are staged, and the **Save** button shows how many are pending. Saving always follows the same path:

1. **Shared data check.** If an edited skill tree, stat row or random group is also used by summons outside the chain you are editing, you choose **Clone** (the edited summon gets its own copy) or **Edit in place** (the change applies to everyone). Edited skills and growth bonuses that are used elsewhere are listed so you can back out.
2. **Review.** The **Changes** tab lists before and after values. The **SQL script** tab shows the equivalent syntax-highlighted SQL, which you can copy.
3. **Write.** Depending on the **Save to** switch in the toolbar:
   - **DB** applies everything in a single transaction after one more confirmation, then reloads the summon from the database.
   - **.sql** writes the script to a file and leaves the database untouched. Staged changes stay staged.

Run the exported script as a standalone transaction in the target database. SQL Server uses `XACT_ABORT ON`. For MariaDB, run the script in the `mariadb` client, which recognizes the delimiter directives and passes the transaction block to the server.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>S</kbd> | Review and save staged changes |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> / <kbd>Ctrl</kbd>+<kbd>Y</kbd> | Undo / redo tree and random group edits |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | Focus the summon search |
| <kbd>F5</kbd> | Reload the current summon from the database |
| <kbd>Insert</kbd> | Add a row to the current tree |
| <kbd>Del</kbd> | Delete the selected row |
| <kbd>Tab</kbd> / <kbd>Enter</kbd> | Commit the cell being edited |
| <kbd>Esc</kbd> | Cancel the cell edit or close a dialog |

Right-click a tree row for the full menu, including the random group actions.

## Build from source

Requires [Rust](https://rustup.rs) 1.88 or newer on Windows.

```powershell
git clone https://github.com/YoSiem/YSMSummonEditor.git
cd YSMSummonEditor
cargo build --release --locked --workspace
```

The build produces the desktop editor at `target\release\ysm-summon-editor.exe` and the console/MCP server at `target\release\ysm.exe`.

## Architecture

The workspace has four crates with strict one-way dependencies:

| Crate | Responsibility |
|---|---|
| [`ysm-core`](crates/ysm-core) | Pure domain logic with no IO: models, the edit session with undo/redo, save planning, review rows, SQL script generation, the stat scaling calculator and the tooltip markup parser. |
| [`ysm-data`](crates/ysm-data) | The `SummonRepository` trait with SQL Server, MariaDB and in-memory implementations, plus settings, `.env.local` loading and the asset index. |
| [`ysm-agent`](crates/ysm-agent) | Shared research and draft workspace, review tokens, SQL export, readback verification, and the `ysm` CLI/MCP server. |
| [`ysm-summon-editor`](crates/ysm-summon-editor) | The [egui](https://github.com/emilk/egui) application: views, dialogs and the background worker. |

The UI thread never queries the database or decodes an image. Views push actions, the application reduces them, and a worker thread owns the connection:

```mermaid
flowchart LR
    Views["Views and dialogs"] -- Action --> App["EditorApp"]
    App -- "reads and mutates" --> Session["EditSession (ysm-core)"]
    App -- Command --> Worker["Worker thread"]
    Worker -- Event --> App
    Worker --> Repo["SummonRepository"]
    Repo --> Sql[("SQL Server / MariaDB")]
    Repo --> Memory[("Demo data")]
```

Where to start when extending the editor:

- **A new query or write:** add a method to `SummonRepository` in [`repository.rs`](crates/ysm-data/src/repository.rs), then implement it in [`mssql/`](crates/ysm-data/src/mssql) and [`memory.rs`](crates/ysm-data/src/memory.rs).
- **A new kind of staged change:** extend `EditSession` in [`session/`](crates/ysm-core/src/session), then `CommitRequest`, `sql_script.rs` and `review.rs`.
- **A new screen:** add a dialog under [`dialogs/`](crates/ysm-summon-editor/src/dialogs), an `Action` that opens it, and its handling in [`app/actions.rs`](crates/ysm-summon-editor/src/app/actions.rs).

Tables read and written: `SummonResource`, `SkillTreeResource`, `SkillResource`, `SummonRandomSkillResource`, `StatResource`, `CreatureLevelBonus`, `CreatureEnhance`, `StringResource`, `ItemResource`.

## Development

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

The MSSQL layer has a smoke test that only runs on request, against a database you point it at:

```powershell
$env:YSM_MSSQL_TEST_CONNECTION = "Server=...;Database=...;User Id=...;Password=...;TrustServerCertificate=True"
cargo test -p ysm-data live_database_smoke_test -- --ignored
```

For the local AurumisRZ setup, configure MariaDB and the client dump in **Settings**, then run the read and transaction checks:

```powershell
cargo test -p ysm-data --test live_mariadb -- --ignored
cargo test -p ysm-data mariadb_commit_preserves_tree_values_and_rolls_back_on_error -- --ignored
```

The transaction check uses temporary tables scoped to its database connection.

Debug builds can play back a UI script and save screenshots, which is how the images in this README were made:

```powershell
$env:YSM_DEV_SCRIPT = "select 1013; stats; wait 20; shot stats.png; quit"
cargo run -p ysm-summon-editor -- --demo
```

The available steps are listed in [`devtools.rs`](crates/ysm-summon-editor/src/app/devtools.rs).

## Coming from the .NET editor

Versions up to and including the last WPF build required the .NET 10 Desktop Runtime. This version replaces it entirely and reads the same `settings.json` and `.env.local`, so an existing setup keeps working without changes.

What behaves differently:

- **`.sql` export is executable.** The original wrote upserts and clone steps as comments. The script now contains real statements and allocates the IDs of cloned rows itself.
- **Reopening an editor keeps staged edits.** The skill and stat editors start from the staged values and measure changes against the database, so applying twice never drops an edit.
- **Tree changes follow row identity.** Inserting a row in the middle of a tree is reviewed as one insert, not as a cascade of updates.
- **Reloading after a clone is correct.** After a shared tree or stat row is cloned on save, the summon is read again, so the editor shows the new IDs.
- **Orphaned placeholder groups are not saved.** An empty random group created by typing a group ID is dropped once no row points at it.

The WPF source remains available in the git history before `v0.1.0-alpha`.

## License

Released under the [MIT License](LICENSE).

---

<div align="center">
made by YoSiem
</div>
