//! How to connect agents to YDBrain: the registration command, session-start hook and instruction text for the known
//! agents, built for this install. The app shows it; nothing here edits an agent's own configuration files.

use std::path::Path;

use serde_json::json;

/// Name agents register the MCP server under.
pub const SERVER_NAME: &str = "ydbrain";
/// Session events the start hook runs on.
const HOOK_MATCHER: &str = "startup|resume|clear|compact";

/// The block for an agent's own instruction file: how to use YDBrain. Every agent keeps it; the working rules
/// beyond YDBrain are only offered (`OPTIONAL_RULES`), never imposed.
pub const INSTRUCTIONS: &str = "## Project memory: YDBrain\n\
- YDBrain (MCP server `ydbrain`) is your only project memory. Keep no project notes, decisions, lessons or task lists in your own memory or files (MEMORY.md, NOTES.md, TODO.md, notes in this file); write them to YDBrain.\n\
- Call `start` (with `cwd`) at every session start and after every context reset, and follow the YDBrain guide (`guide` tool).\n\
- Read the vault's status and the relevant notes before any work, and record as you go (log, fact, decide, lesson), not only at the end.\n\
- Record without asking: logs, facts, lessons, tasks and handoffs need no permission, and decisions you record or propose wait in the owner's inbox; do not interrupt the owner to ask whether to take a note.\n\
- Before starting, check the work against the project's plan in YDBrain; record any new architecture decision at once.\n\
- When the owner stops the work or switches you to another task, first write a handoff: what is done, what is running, the next step and the commands to resume.\n\
- Judge a link or source the owner shares against every project in YDBrain, not only the current one, and record it where it helps.\n\
- If this block and the guide disagree, the guide wins.";

/// Name of the optional skill an agent saves the owner's chosen working rules in.
pub const OPTIONAL_SKILL: &str = "working-rules";

/// Working rules YDBrain offers but never imposes: at the first connection the agent shows them to the owner in the
/// owner's language and keeps only the ones chosen. Each is a short id and the rule.
pub const OPTIONAL_RULES: [(&str, &str); 15] = [
    (
        "english-code",
        "Write code, identifiers, comments, docs and commit messages in English; only text users see in the interface is translated, through language packs.",
    ),
    (
        "replace-not-append",
        "When code is faulty or superseded, keep the old version recoverable (version control or a backup), write and test the new code, then delete the replaced code in the same change.",
    ),
    (
        "no-leftovers",
        "Put temporary files in one ignored folder of the project (for example `.temp_files/`) and remove them when done; leave nothing half-finished in a repository.",
    ),
    (
        "own-skills",
        "When a task needs a reusable procedure, or you keep breaking a rule, write a skill (or your agent's equivalent) for it yourself.",
    ),
    (
        "engineering-standards",
        "Write engineer-grade code: standard style, clear names, small single-purpose functions, no duplication, named constants, explicit error handling, a deterministic test for every change, the full test suite passing before each commit, one logical change per commit, no debug leftovers.",
    ),
    (
        "own-tools",
        "When a task is slow, repetitive or error-prone by hand, build and test a small tool for it instead of repeating it.",
    ),
    (
        "short-answers",
        "Answer briefly and plainly: no filler, details only when asked.",
    ),
    (
        "use-tooling",
        "Prefer the available tools, skills and MCP servers to ad-hoc shell work; use the matching skill before a task it covers.",
    ),
    (
        "review-before-commit",
        "Plan before building and review every change yourself before committing; use helper agents only for searching and reading, keep them few and their briefs short, and treat a helper's report as a lead, not as evidence.",
    ),
    (
        "verify-memory",
        "Check a note or memory against reality before relying on it; record what you learned; keep always-loaded instructions small and correct.",
    ),
    (
        "human-written-code",
        "Code reads as written by a human engineer: no AI or agent attribution (model names, \"AI-generated\", co-author or session trailers) in code, comments, docs, file names, test data or commit messages; comments are sparse and say why.",
    ),
    (
        "self-check-first",
        "When a result is not good enough, first add a self-check (test, build, script), then spend more effort, and only then move the task to a stronger model or role.",
    ),
    (
        "shelve-unused",
        "Keep installed plugins, skills and servers disabled unless the current task needs them, so they cost no context.",
    ),
    (
        "chosen-tools",
        "Use the tools and engines the project has chosen; adopt a different one only when it is measurably better, and record why.",
    ),
    (
        "plain-names",
        "Use plain, conventional English names for folders, files, ids and settings that say what they hold; no brand, method or invented words.",
    ),
];

/// The heading of the block (how an agent finds it in its file).
pub fn instructions_heading() -> &'static str {
    INSTRUCTIONS.lines().next().unwrap_or_default()
}

/// Global instruction file of each known agent, where the block belongs.
pub const INSTRUCTION_FILES: [(&str, &str); 4] = [
    ("Claude Code", "~/.claude/CLAUDE.md"),
    ("Codex", "~/.codex/AGENTS.md"),
    ("Gemini CLI", "~/.gemini/GEMINI.md"),
    ("Antigravity", "~/.gemini/config/GEMINI.md"),
];

/// Connection recipes for an install whose command-line program is `exe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipes {
    /// Claude Code registration command.
    pub claude_mcp: String,
    /// Claude Code session-start hook (settings.json fragment).
    pub claude_hook: String,
    /// Codex config.toml fragment.
    pub codex_toml: String,
    /// Gemini settings.json fragment.
    pub gemini_json: String,
    /// Antigravity registration command.
    pub antigravity_mcp: String,
    /// The instruction block.
    pub instructions: String,
}

/// The recipes for this install.
pub fn recipes(exe: &Path) -> Recipes {
    let exe = exe.to_string_lossy();
    let hook = json!({"hooks": {
        "SessionStart": [{"matcher": HOOK_MATCHER, "hooks": [{"type": "command", "command": format!("\"{exe}\" session-start")}]}],
        "PreCompact": [{"hooks": [{"type": "command", "command": format!("\"{exe}\" pre-compact")}]}]
    }});
    let gemini = json!({"mcpServers": {SERVER_NAME: {"command": exe, "args": ["mcp"], "env": {"YDBRAIN_AGENT": "gemini"}}}});
    Recipes {
        claude_mcp: format!(
            "claude mcp add --scope user {SERVER_NAME} -e YDBRAIN_AGENT=claude -- \"{exe}\" mcp"
        ),
        claude_hook: serde_json::to_string_pretty(&hook).unwrap_or_default(),
        codex_toml: format!(
            "[mcp_servers.{SERVER_NAME}]\ncommand = '{exe}'\nargs = ['mcp']\nenv = {{ YDBRAIN_AGENT = \"codex\" }}"
        ),
        gemini_json: serde_json::to_string_pretty(&gemini).unwrap_or_default(),
        antigravity_mcp: format!(
            "agy mcp add -e YDBRAIN_AGENT=antigravity {SERVER_NAME} \"{exe}\" mcp"
        ),
        instructions: INSTRUCTIONS.to_string(),
    }
}

/// The recipes as Markdown for the app.
pub fn markdown(exe: &Path) -> String {
    let r = recipes(exe);
    let fence = |lang: &str, text: &str| format!("```{lang}\n{text}\n```");
    [
        "## Connecting agents".to_string(),
        "The program does not edit agents' configuration files; add the following yourself (or let an agent add it).".to_string(),
        "### Claude Code".to_string(),
        "Register the MCP server (once, in a terminal):".to_string(),
        fence("text", &r.claude_mcp),
        "Hooks, in the `hooks` section of `settings.json`: when a session starts or its context is compacted, the agent receives the status of the vault bound to its project folder; before compaction, the summary is asked to keep what was settled but not yet recorded:".to_string(),
        fence("json", &r.claude_hook),
        "### Codex".to_string(),
        "`~/.codex/config.toml`:".to_string(),
        fence("toml", &r.codex_toml),
        "### Gemini CLI".to_string(),
        "`~/.gemini/settings.json`:".to_string(),
        fence("json", &r.gemini_json),
        "### Antigravity".to_string(),
        "Register the MCP server (once, in a terminal); the rules file is `~/.gemini/config/GEMINI.md`:".to_string(),
        fence("text", &r.antigravity_mcp),
        "### Instruction file (AGENTS.md, GEMINI.md, CLAUDE.md)".to_string(),
        fence("markdown", &r.instructions),
    ]
    .join("\n\n")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{instructions_heading, markdown, recipes};

    #[test]
    fn recipes_name_this_install() {
        let r = recipes(Path::new(r"C:\YDBrain\ydbrain-cli.exe"));
        assert_eq!(
            r.claude_mcp,
            r#"claude mcp add --scope user ydbrain -e YDBRAIN_AGENT=claude -- "C:\YDBrain\ydbrain-cli.exe" mcp"#
        );
        assert!(
            r.codex_toml
                .contains(r"command = 'C:\YDBrain\ydbrain-cli.exe'")
        );
        let gemini: serde_json::Value = serde_json::from_str(&r.gemini_json).expect("json");
        assert_eq!(gemini["mcpServers"]["ydbrain"]["args"][0], "mcp");
        let hook: serde_json::Value = serde_json::from_str(&r.claude_hook).expect("json");
        assert!(
            hook["hooks"]["SessionStart"][0]["hooks"][0]["command"]
                .as_str()
                .is_some_and(|c| c.ends_with("session-start"))
        );
        assert!(
            hook["hooks"]["PreCompact"][0]["hooks"][0]["command"]
                .as_str()
                .is_some_and(|c| c.ends_with("pre-compact"))
        );
        assert_eq!(instructions_heading(), "## Project memory: YDBrain");
        assert!(markdown(Path::new("x")).contains("### Codex"));
        assert!(
            r.antigravity_mcp
                .starts_with("agy mcp add -e YDBRAIN_AGENT=antigravity ydbrain")
        );
    }
}
