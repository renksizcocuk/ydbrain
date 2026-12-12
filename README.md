# YDBrain

Local desktop app that keeps each project's memory in a vault, for you and for AI coding agents alike. A **vault** is a folder of Markdown notes for one project: its decisions, facts, lessons, tasks and free notes. Everything stays on your computer: no account, no telemetry, no network use while it runs. Written in Rust from the engine to the window.

![The brain view of a project vault: its goal, the last handoff, next tasks, the do-not-redo list and the decisions in force](.github/images/brain.png)

Türkçe: [README.tr.md](README.tr.md). The interface is available in Turkish, English and Chinese; you can add your own language pack (see [Languages](#languages)).

## Start in 60 seconds (Windows 10 or 11)

1. Download `YDBrain-<version>-setup.exe` from the [releases page](https://github.com/renksizcocuk/ydbrain/releases/latest) and run it. Windows may say "Windows protected your PC": choose **More info**, then **Run anyway** (see [Why the programs are not signed](#why-the-programs-are-not-signed)). The installer wizard asks for its language (English, Turkish or Chinese; YDBrain then opens in it), shows the license, lets you keep the suggested folder or choose another with **Browse**, offers a desktop shortcut, installs without administrator rights and opens YDBrain.
2. In the left panel, press **＋ vault** and give your project a name. The program lays out the vault for you.
3. Write notes, or open the brain view (the brain icon on the left edge) to see the vault's status, decisions and lessons.
4. Connect your coding agent: the brain view's **Guide** tab shows the exact commands for the common agents, with the paths of your install; copy them from there. For Claude Code with the installer, in PowerShell, it reads:

   ```text
   claude mcp add --scope user ydbrain -e YDBRAIN_AGENT=claude -- "$env:LOCALAPPDATA\Programs\YDBrain\ydbrain-cli.exe" mcp
   ```

From then on the agent starts each session with the vault's status and records what was decided and learned. Agents talk to YDBrain through the Model Context Protocol (MCP), a standard way for coding agents to use local tools.

## Verify the download

Each release file has a `.sha256` file next to it. In PowerShell, in the download folder:

```text
(Get-FileHash .\YDBrain-<version>-setup.exe).Hash -eq (Get-Content .\YDBrain-<version>-setup.exe.sha256).Split(' ')[0]
```

It prints `True` when the file is intact. The same works for the zip.

## Why the programs are not signed

YDBrain is an individual open-source project, so no code signing certificate has been bought for it and its programs are not signed. That is why Windows SmartScreen and some antivirus programs warn when you run them for the first time. The programs work the same either way. To be sure your copy is the published one, compare its SHA-256 with the `.sha256` file as shown above; the Microsoft components the installer may download are signed by Microsoft, and the installer checks that signature before it installs them.

## Install, update and remove

- **Installer** (`YDBrain-<version>-setup.exe`): a wizard (language, license, folder, desktop shortcut, progress, finish). It suggests `%LOCALAPPDATA%\Programs\YDBrain`; any folder you can write to works (one that needs administrator rights, such as `Program Files`, does not). It adds YDBrain to the Start menu and to **Settings › Apps**; your vaults are in `vaults\` inside the folder you chose. Keep the folder where it is afterwards: agents connect to the program by its path.
- **Portable** (`YDBrain-<version>-windows-portable.zip`): extract it and run `YDBrain.exe`. Agents start `ydbrain-cli.exe` by its full path, so on its first start the portable copy offers to move itself into the standard folder `%LOCALAPPDATA%\Programs\YDBrain`, where it stays put. If you keep it elsewhere and move the folder later, YDBrain notices on its next start and points the agents' settings (Claude Code, Codex, Gemini CLI, Antigravity) and its shortcuts at the new folder, keeping a copy of every file it changes in `data\backups\agent-settings\`; restart any agent that was open.
- **Update:** close YDBrain and your agents (they keep `ydbrain-cli.exe` open), then run the new installer. Before it replaces anything it makes a restore point in `rollback\<old version>\`: the old program, a checked image of every vault (also written into your backup folder when you chose one) and the program data. The new version then checks every vault file against that image; if the check fails, the old program is put back at once. Later, **YDBrain - Restore previous version** in the Start menu (or Settings › Backup › Previous versions) brings back the program, the vaults and the settings from before the update; notes written since are moved into a `vaults.after-<date>` folder, not deleted. The last two restore points are kept. For the portable copy, replace the program files and keep `vaults\` and `data\`.
- **Remove:** uninstall from **Settings › Apps**; the program files and its shortcuts go, your vaults, data and restore points stay in the folder. For the portable copy, delete its folder.

YDBrain always uses the folder it is in: vaults in `vaults\`, program data in `data\` (the search index in `data\index\` is rebuilt from the notes whenever it is missing). For backups, see [Backups](#backups). It needs nothing else installed: the programs carry their own runtime, and the window uses the Microsoft Edge WebView2 component that ships with Windows 10 and 11. The installer checks for the Microsoft Visual C++ Runtime and WebView2 and, only when one is missing, downloads it from Microsoft, checks Microsoft's signature and installs it (the portable app asks first); that needs the internet once, and nothing is downloaded on a computer that has both.

## What you get

| | |
|---|---|
| **Plain files** | A vault is a folder of Markdown files with YAML front matter. Open them in any editor; nothing is locked in. |
| **Settled decisions stay settled** | A decision has a status and a verdict on its subject. An accepted decision is frozen; only a new decision on the same subject replaces it. |
| **Two doors, one engine** | The window (you) and agents (through the MCP server) use the same engine and rules. |
| **Agents record, you confirm** | Agents record only decisions you made (with your words) or propose; you confirm or accept in the inbox. |
| **Lessons** | One thing learned per card, with sources and typed links, confirmed when it comes up again. |
| **Feedback** | Agents mark a decision, fact or lesson correct, wrong or stale; wrong and stale ones are flagged in health and STATUS until checked. |
| **Search that knows its limits** | One ranking for you and agents: field-weighted BM25 lifted by record type, feedback, freshness and links between notes. A persistent index keeps it fast; agent search stays within a character budget, counts what it left out and says plainly when nothing matches. |
| **Safe writes** | Backups before moves, undo for renames and moves, no deletes; the same handoff sent twice leaves one record. |
| **Backups** | An image of every vault, written on your schedule into a folder you choose (a cloud drive's folder, a network share, a USB disk) and restored as new vaults. |
| **Safe updates** | Every update keeps the previous version with a checked image of your vaults; a failed check puts it back, and one click restores it later. |
| **Offline** | The window talks only to its own engine; the agent server uses stdio. No network at run time. |

## Views

The window opens on your notes; the icons on the left edge switch to the other views.

| | |
|---|---|
| ![Notes: the vault tree, a note in split view, its properties, links and headings](.github/images/notes.png) | ![Decisions: each with its verdict, subject and whether the owner confirmed it](.github/images/decisions.png) |
| ![Board: the tasks of every vault by status](.github/images/board.png) | ![Vault graph: every vault as a lobe, notes as points, links between them](.github/images/graph.png) |

| View | What it does |
|---|---|
| **Notes** | File tree of the vaults, note editor with tabs and live preview, side pane, links and backlinks, embeds, file operations with undo, full-text search |
| **Brain** | A vault's status (per scope), decisions, registry, lessons, the owner's inbox, health, vault settings (type, goal, scopes, archive) and the agent guide |
| **Board** | The task boards of every vault on one surface: columns, filter, rows by project or heading, peek panel, drag and drop |
| **Vaults** | Graph of all vaults, and the local graph of the open note |
| **Settings** | Interface language, desktop shortcut and keyboard shortcuts |

## Vaults

Every vault has a type: **project** (a goal and an end condition), **ongoing** (lasting work with no end), **shared** (knowledge the other vaults read, e.g. `Shared`: rules, verdicts on models and tools, lessons) or **archived** (finished, read-only). Sub-projects are **scopes** inside a vault: decisions, facts, tasks, handoffs and logs carry their scope, each scope has its own board and current handoff, and a session picks its scope by name, by folder pattern or by default. A vault reads its shared vaults by reference: shared verdicts join check and the do-not-redo list, and a local verdict overrides a shared one only with an owner-confirmed exception.

The program creates every vault itself (`vault_open`; the window's **＋ vault** calls the same function):

```text
decisions/           decisions
facts/               facts (one active value per key)
lessons/             lessons (one thing learned each, linked)
handoffs/            handoffs (the newest per scope is current)
logs/                one log file per day, append only
tasks/tasks.md       task board (tasks/<scope>/tasks.md per scope)
notes/               free notes
aliases.yaml         subject aliases
.ydbrain/vault.yaml  schema version, type, goal, subjects, shared vaults, scopes, project folder, archive state, exclude
STATUS.md            opening status, generated after the first session or write (handoff, do-not-redo list, approved subjects, decisions, next tasks, warnings)
INDEX.md             index, generated with STATUS.md: current verdict per subject, current facts, lesson register
```

Hidden folders and the folders tools fill (`node_modules`, `target`, `dist`, `build`, `__pycache__`, `venv`) are never read. List more folder names under `exclude:` in `.ydbrain/vault.yaml` to leave them out of the index, search, graph and tree.

## Backups

Settings › Backup › **Choose folder…** picks any folder, and YDBrain writes an image of all your vaults into it at
once and then on its own, as often as you set (every hour, every 6 hours, every day or every week), keeping the
number of images you choose. Pick the folder of a cloud drive (Google Drive, OneDrive, Dropbox, Yandex Disk) and its
own program uploads the images; pick a network share or a USB disk to keep them off this computer. YDBrain itself
never goes online.

- An image is one zip with every vault and a manifest of each file's checksum. It is built and checked in the
  install first, then copied into the folder under a temporary name and renamed, so the folder never holds half an
  image. Only files named like `ydbrain-<date>-<time>-<computer>.zip` are ever pruned; other files in the folder are
  not touched.
- A failed backup (a disk not connected, a folder that is gone) shows in red in the settings; it is never skipped
  silently.
- **Restore** in the same tab brings an image back as new vaults next to the ones you have; nothing is overwritten.
  On a new computer, install YDBrain, choose the same folder and restore the newest image.
- Automatic backups run while the window is open. To back up while it is closed, schedule
  `ydbrain-cli.exe backup --if-due` in the Windows Task Scheduler; agents can run the same command.

## Agents

`ydbrain-cli.exe mcp` is the MCP server (stdio). A connecting agent receives the guide (how vaults work and the rules) as its instructions and works through these tools: `vault_list`, `vault_info`, `vault_open`, `start`, `check`, `query`, `decide`, `fact`, `lesson`, `lesson_confirm`, `lesson_retract`, `feedback`, `walk`, `task`, `log`, `handoff`, `health`, `alias`, `vault_set`, `scope_add`, `scope_close`, `record_move_scope`, `vault_archive`, `vault_unarchive`, `practices`, `guide`. Writes to a vault's records (decide, fact, lesson, task, log, handoff and the like) need the session token from `start` and are refused when decisions changed since. `practices` serves short working methods (Shape Up, a done checklist, effective decisions, learning loops) that agents fetch when the situation comes up.

`ydbrain-cli.exe session-start` is a session-start hook that gives the agent the status of the vault bound to its working folder, also after compaction; `ydbrain-cli.exe pre-compact` asks the compaction summary to keep every decision, fact, lesson or task the owner settled that is not recorded yet. The **Guide** tab shows the registration command, the hooks and the instruction text for the common agents; connecting is done by the agent with that command. The block an agent adds to its own instruction file at its first connection holds only how to work with YDBrain. The guide also offers optional working rules (English code, tested single-purpose changes, no leftovers, no AI attribution in code, plain names and more): the agent shows them to you in your language, and keeps only the ones you choose, as a skill you can change.

### Where agents keep the program path

Each agent stores the full path of `ydbrain-cli.exe` in its own settings when it connects:

| Agent | Connected with | Settings file that holds the path |
|---|---|---|
| Claude Code | `claude mcp add ...` and the hooks in `settings.json` | `%USERPROFILE%\.claude.json`, `%USERPROFILE%\.claude\settings.json` |
| Codex | `[mcp_servers.ydbrain]` | `%USERPROFILE%\.codex\config.toml` |
| Gemini CLI | `mcpServers` | `%USERPROFILE%\.gemini\settings.json` |
| Antigravity | `agy mcp add ...` | `%USERPROFILE%\.gemini\config\mcp_config.json` |

That is why the program should stay in one folder (the installer uses `%LOCALAPPDATA%\Programs\YDBrain`, and a portable copy offers to move there on its first start), and why updates and rollbacks never change the path. YDBrain changes these files in one case only: when it starts from a different folder than last time, it replaces the exact old path of `ydbrain-cli.exe` with the new one in the files above, changes nothing else in them, keeps a copy of each changed file in `data\backups\agent-settings\` and tells you how many it updated. Restart an agent that was open at that moment.

## Languages

The bundled packs are in `locales\`. To add a language, copy `locales\en.json` to `data\locales\<code>.json` (for example `de.json`), translate the values and set its `_meta` name; it appears under **Settings › Language**. A missing key falls back to English.

## Build from source

1. Install [Git for Windows](https://git-scm.com/download/win) (the scripts run in Git Bash), the [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the "Desktop development with C++" workload, and [Rust](https://rustup.rs) (stable, MSVC toolchain).
2. Add the WebAssembly target and the window build tools:

   ```text
   rustup target add wasm32-unknown-unknown
   cargo install trunk --version 0.22.2 --locked
   cargo install wasm-bindgen-cli --version 0.2.130 --locked
   ```

   For the installer, also install [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`winget install JRSoftware.InnoSetup`); the script looks for it in your programs folder, or set `ISCC` to its `ISCC.exe`.

3. Clone the repository and open Git Bash in its folder.
4. `bash tools/package.sh` fetches the crates, builds the window, the app (`YDBrain.exe`), the agent server (`ydbrain-cli.exe`) and the installer helper, compiles the installer wizard (`installer\ydbrain.iss`), and writes the zip, the setup file and their SHA-256 files to `dist\`.

## Development

```text
bash tools/gate.sh                 # the commit gate: no JavaScript files, window build, formatting, lints, every test
```

The gate builds the window first, because the app embeds it; run `trunk build` in `crates/ydbrain-ui` once before a plain `cargo test`. The test suites are kept on the maintainers' machines and are not part of this repository; the gate runs whichever are present. The program sees only its own folder: vaults in `vaults\` and data in `data\` next to the executable; tests use `YDBRAIN_ROOT` to run on a temporary copy.

## Repository layout

```text
crates/ydbrain-core/       vault engine: records, queries, ranking, note index, status, health, sessions, service, notes, files, moves, verbs, preview
crates/ydbrain-host/       install folders, local clock, Windows shell helpers (shortcuts, message boxes)
crates/ydbrain-cli/        ydbrain-cli.exe: the MCP server and the agents' hooks
crates/ydbrain-app/        YDBrain.exe: the window's shell (Tauri, WebView2)
crates/ydbrain-ui/         the window, written in Rust (Leptos) and compiled to WebAssembly; its stylesheets
crates/ydbrain-ui-model/   the window's logic without the DOM (commands, board, graph, switcher, layout)
crates/ydbrain-i18n/       language packs: choosing a language and translating, shared by the engine, the window and the installer
crates/ydbrain-setup/      ydbrain-setup-helper.exe: the installer's restore point, check and rollback
installer/                 ydbrain.iss: the installer wizard (Inno Setup) and its Chinese messages
ui/locales/                the bundled language packs
tools/                     commit gate and packaging
```

`vaults/` and `data/` stay outside the repository.

## License

MIT, see [`LICENSE`](LICENSE). Third-party notices: [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
