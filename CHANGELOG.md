# Changelog

## 0.1.1 (unreleased)

- The Claude Code registration command in the Guide tab and the READMEs puts the server name before `-e`; current
  Claude Code versions read the name after `-e` as another environment variable and refused the command.

## 0.1.0 (2026-12-12)

First public version, written in Rust from the engine to the window.

- Vaults of plain Markdown files: decisions with verdicts per subject, facts, lessons, handoffs, logs and task
  boards, per project and per scope; shared vaults read by reference.
- The desktop window (Tauri and WebView2, Leptos compiled to WebAssembly): notes with tabs, live preview and a side
  pane, the brain view, the board of all vaults, the vault graph and settings, in Turkish, English and Chinese plus
  user language packs.
- The MCP server (`ydbrain-cli.exe mcp`), the session-start hook and the pre-compaction hook for coding agents, over
  the same engine.
- One search ranking for the window and agents (field-weighted BM25 with record type, feedback, freshness and note
  links) over a persistent index rebuilt from the notes when needed.
- Feedback on records (correct, wrong, stale), agent search ranked by relevance within a character budget, safe
  writes (backups, undo, no deletes, one record for a repeated handoff, writes kept inside the vaults folder, links
  and junctions that lead out refused).
- Backups: an image of all vaults written into a folder the owner chooses (a cloud drive's folder, a network share,
  a USB disk), at once and then on a chosen schedule, checked before it lands, old images pruned, failures shown, and
  restored as new vaults; also `ydbrain-cli.exe backup [--if-due]` for agents and the Task Scheduler.
- A portable copy offers once to move into the standard folder; a moved program points the agents' settings files
  and its shortcuts at its new folder (a copy of each changed file is kept).
- Safe updates: the installer makes a restore point (old program, checked vault image, program data) before it
  replaces anything, the new version checks the vaults against it and a failed check puts the old program back;
  "Restore previous version" in the Start menu brings program, vaults and settings back later, keeping later notes aside.
- An installer wizard (Inno Setup): language, license, folder of your choice, desktop shortcut, progress and
  finish; the language chosen there is YDBrain's first language, and updates stay in the folder chosen first.
- Every message, error and health finding in the interface language.
- Installer (`YDBrain-<version>-setup.exe`) without administrator rights, listed in Settings › Apps, refusing to
  replace files in use; portable zip; each with a SHA-256 file.
