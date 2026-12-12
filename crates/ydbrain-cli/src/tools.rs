//! MCP tool definitions: each tool is one vault-service verb with its input schema. The agent door adds nothing of its
//! own; the app calls the same service functions. Descriptions come from the guide, so tools and guide never drift.

use serde_json::{Map, Value as Json, json};
use ydbrain_core::error::Result;
use ydbrain_core::guide;
use ydbrain_core::lessons::{BODY_MAX, LINK_TYPES, SUBJECTS_MAX, TITLE_MAX};
use ydbrain_core::practices;
use ydbrain_core::schema::{
    ARCHIVED, DEFAULT_SCOPE, FACT_TTL_DAYS, NEW_LESSONS_PER_HANDOFF, VAULT_TYPES, VERDICTS,
};
use ydbrain_core::service::{self, Ctx, Env};

/// Most results a query may ask for.
const QUERY_LIMIT_MAX: u32 = 200;
/// Largest character budget of one query.
const QUERY_BUDGET_MAX: u32 = 60_000;

/// Whether a tool only reads or also writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Reads only.
    Read,
    /// May write.
    Write,
}

/// One tool.
pub struct Tool {
    /// Tool name.
    pub name: &'static str,
    /// Whether it only reads.
    pub read_only: bool,
    /// Input schema.
    pub input_schema: Json,
}

fn text(description: &str) -> Json {
    json!({"type": "string", "description": description})
}

fn texts(description: &str) -> Json {
    json!({"type": "array", "items": {"type": "string"}, "description": description})
}

fn choice(values: &[&str]) -> Json {
    json!({"type": "string", "enum": values})
}

fn choice_with(values: &[&str], description: &str) -> Json {
    json!({"type": "string", "enum": values, "description": description})
}

fn tool(
    name: &'static str,
    access: Access,
    properties: Vec<(&str, Json)>,
    required: &[&str],
) -> Tool {
    let props: Map<String, Json> = properties
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    let mut schema = Map::new();
    schema.insert("type".into(), json!("object"));
    schema.insert("properties".into(), Json::Object(props));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    Tool {
        name,
        read_only: access == Access::Read,
        input_schema: Json::Object(schema),
    }
}

fn lesson_fields() -> Vec<(&'static str, Json)> {
    vec![
        (
            "title",
            text(&format!(
                "one sentence stating the claim, at most {TITLE_MAX} characters"
            )),
        ),
        (
            "body",
            text(&format!(
                "the idea in your own words, at most {BODY_MAX} characters"
            )),
        ),
        (
            "subjects",
            texts(&format!("1-{SUBJECTS_MAX} subjects (aliases resolve)")),
        ),
        (
            "sources",
            texts("record ids (D-0003, H-0002), \"test: <command> rc=<code>\", file paths or URLs"),
        ),
        (
            "links",
            texts(&format!(
                "type:ID or type:ID|reason; types: {}",
                LINK_TYPES.join(", ")
            )),
        ),
        (
            "new_subject",
            json!({"type": "boolean", "description": "true when a subject is new on purpose (listed for the owner)"}),
        ),
        (
            "merge",
            text("id of the similar lesson to confirm instead of writing a new one"),
        ),
        (
            "override_reason",
            text("why this lesson must exist next to the similar ones"),
        ),
    ]
}

/// Every tool, in the order agents see them.
#[expect(
    clippy::too_many_lines,
    reason = "one table of tool schemas reads best in one place"
)]
pub fn tools() -> Vec<Tool> {
    let vault = || ("vault", text("vault name (see vault_list)"));
    let token = || ("token", text("session token from start"));
    let scope = || {
        (
            "scope",
            text(&format!(
                "scope (sub-project); default: your session's scope, \"{DEFAULT_SCOPE}\" is the whole vault"
            )),
        )
    };
    let types: Vec<&str> = VAULT_TYPES
        .iter()
        .copied()
        .filter(|t| *t != ARCHIVED)
        .collect();
    let kinds: Vec<&str> = FACT_TTL_DAYS.iter().map(|(k, _)| *k).collect();
    let lesson_items = Json::Object(
        lesson_fields()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    );
    let mut lesson_props = vec![vault(), token()];
    lesson_props.extend(lesson_fields());
    lesson_props.push((
        "occasion",
        choice_with(&["test", "decision"], "test: right after a recorded test/check; decision: when a decision changed (handoff lessons go with handoff)"),
    ));
    vec![
        tool("vault_list", Access::Read, vec![], &[]),
        tool("vault_info", Access::Read, vec![vault()], &["vault"]),
        tool(
            "vault_open",
            Access::Write,
            vec![
                ("name", text("vault name")),
                ("description", text("one-line purpose")),
                (
                    "folder",
                    text("absolute project folder; agents started there get this vault"),
                ),
                (
                    "type",
                    choice_with(
                        &types,
                        "vault type when the vault is created (default project)",
                    ),
                ),
                ("goal", text("project only: what it must achieve")),
                ("end_condition", text("project only: when it is done")),
                (
                    "subjects",
                    texts("what the vault is about (used to bring in shared memory)"),
                ),
            ],
            &["name"],
        ),
        tool(
            "start",
            Access::Read,
            vec![
                (
                    "vault",
                    text("vault name; leave out to use the vault bound to cwd"),
                ),
                (
                    "cwd",
                    text("your working folder (finds the vault and the scope)"),
                ),
                ("scope", text("scope to work in")),
            ],
            &[],
        ),
        tool(
            "check",
            Access::Read,
            vec![
                vault(),
                ("subject", text("model, tool, engine or topic name")),
                (
                    "scope",
                    text("scope to judge from (default: the vault's default scope)"),
                ),
            ],
            &["vault", "subject"],
        ),
        tool(
            "query",
            Access::Read,
            vec![
                vault(),
                ("id", text("record id, e.g. D-0001")),
                (
                    "type",
                    choice(&["decision", "fact", "lesson", "handoff", "task", "note"]),
                ),
                ("status", text("status filter")),
                ("verdict", choice(&VERDICTS)),
                ("subject", text("subject (aliases resolve)")),
                (
                    "scope",
                    text("only records and tasks of this scope (sub-project)"),
                ),
                ("text", text("words that must all appear")),
                (
                    "limit",
                    json!({"type": "integer", "minimum": 1, "maximum": QUERY_LIMIT_MAX}),
                ),
                (
                    "budget",
                    json!({"type": "integer", "minimum": 1, "maximum": QUERY_BUDGET_MAX, "description": "most characters of results; what does not fit is counted in omitted"}),
                ),
            ],
            &["vault"],
        ),
        tool(
            "decide",
            Access::Write,
            vec![
                vault(),
                token(),
                scope(),
                (
                    "action",
                    choice_with(
                        &["record", "propose", "deprecate"],
                        "record = the owner's decision; propose = your suggestion; deprecate = the owner retired a decision",
                    ),
                ),
                ("title", text("one-line decision")),
                ("subject", text("what it is about")),
                ("verdict", choice(&VERDICTS)),
                ("body", text("reasoning and details (Markdown)")),
                (
                    "source_quote",
                    text("the owner's exact words (required for record and deprecate)"),
                ),
                (
                    "supersedes",
                    text("id of the current decision in this scope that this replaces"),
                ),
                ("id", text("decision id (deprecate)")),
                ("review_after", text("YYYY-MM-DD")),
                ("class", choice_with(&["rule"], "a standing rule")),
                (
                    "exception_of",
                    text(
                        "shared verdict this deliberately departs from, e.g. Shared:D-0003 (the owner confirms)",
                    ),
                ),
            ],
            &["vault", "action", "token"],
        ),
        tool(
            "fact",
            Access::Write,
            vec![
                vault(),
                token(),
                scope(),
                ("action", choice(&["set", "verify"])),
                ("key", text("dotted key, e.g. path.wan2gp")),
                ("value", text("value (set)")),
                ("title", text("readable title")),
                ("kind", choice(&kinds)),
                ("body", text("details")),
            ],
            &["vault", "key", "token"],
        ),
        tool(
            "lesson",
            Access::Write,
            lesson_props,
            &[
                "vault", "token", "occasion", "title", "body", "subjects", "sources",
            ],
        ),
        tool(
            "lesson_confirm",
            Access::Write,
            vec![
                vault(),
                token(),
                ("id", text("lesson id, e.g. L-0012")),
                ("sources", texts("where you met it again")),
            ],
            &["vault", "token", "id"],
        ),
        tool(
            "lesson_retract",
            Access::Write,
            vec![
                vault(),
                token(),
                ("id", text("lesson id")),
                ("reason", text("why it is wrong")),
            ],
            &["vault", "token", "id", "reason"],
        ),
        tool(
            "feedback",
            Access::Write,
            vec![
                vault(),
                token(),
                ("id", text("decision, fact or lesson id, e.g. D-0003")),
                (
                    "verdict",
                    choice_with(
                        &["correct", "wrong", "stale"],
                        "correct = still true; wrong = it was never right; stale = no longer true",
                    ),
                ),
                ("note", text("what you saw that shows it")),
            ],
            &["vault", "token", "id", "verdict"],
        ),
        tool(
            "walk",
            Access::Read,
            vec![vault(), ("id", text("lesson id, e.g. L-0012"))],
            &["vault", "id"],
        ),
        tool(
            "task",
            Access::Write,
            vec![
                vault(),
                token(),
                scope(),
                (
                    "action",
                    choice(&["add", "claim", "status", "done", "drop"]),
                ),
                ("text", text("task text (exact or a unique part)")),
                (
                    "line",
                    json!({"type": "integer", "description": "line number from query"}),
                ),
                ("status", choice(&["todo", "doing", "waiting", "done"])),
                ("reason", text("why it is dropped")),
                ("group", text("board group for add")),
            ],
            &["vault", "action", "token"],
        ),
        tool(
            "log",
            Access::Write,
            vec![vault(), token(), scope(), ("text", text("what was done"))],
            &["vault", "text", "token"],
        ),
        tool(
            "handoff",
            Access::Write,
            vec![
                vault(),
                token(),
                scope(),
                ("title", text("short title")),
                ("done", text("what is done")),
                ("running", text("what is still running")),
                ("next", text("the next step")),
                ("resume", text("commands to resume")),
                ("body", text("anything else")),
                (
                    "lessons",
                    json!({"type": "array", "maxItems": NEW_LESSONS_PER_HANDOFF, "description": "what you learned this session, one lesson each", "items": {"type": "object", "required": ["title", "body", "subjects", "sources"], "properties": lesson_items}}),
                ),
            ],
            &["vault", "token", "next"],
        ),
        tool(
            "health",
            Access::Write,
            vec![
                vault(),
                ("repair", json!({"type": "boolean"})),
                ("token", text("needed only with repair")),
            ],
            &["vault"],
        ),
        tool(
            "alias",
            Access::Write,
            vec![
                vault(),
                token(),
                ("subject", text("canonical subject")),
                ("alias", text("other name for it")),
            ],
            &["vault", "subject", "alias", "token"],
        ),
        tool(
            "vault_set",
            Access::Write,
            vec![
                vault(),
                token(),
                ("goal", text("project goal")),
                ("end_condition", text("when the project is done")),
                ("subjects", texts("what the vault is about")),
                ("shared_vaults", texts("resource vaults to read")),
                ("default_scope", text("scope used when none is picked")),
                ("project_folder", text("absolute folder")),
                ("type", choice_with(&types, "owner only")),
            ],
            &["vault", "token"],
        ),
        tool(
            "scope_add",
            Access::Write,
            vec![
                vault(),
                token(),
                ("name", text("scope name")),
                (
                    "paths",
                    texts("folder patterns relative to the project folder, e.g. suno/**"),
                ),
            ],
            &["vault", "token", "name"],
        ),
        tool(
            "scope_close",
            Access::Write,
            vec![vault(), token(), ("name", text("scope name"))],
            &["vault", "token", "name"],
        ),
        tool(
            "record_move_scope",
            Access::Write,
            vec![
                vault(),
                token(),
                ("id", text("decision, fact or handoff id")),
                ("scope", text("target scope")),
            ],
            &["vault", "token", "id", "scope"],
        ),
        tool(
            "vault_archive",
            Access::Write,
            vec![vault(), ("reason", text("why the vault is finished"))],
            &["vault"],
        ),
        tool("vault_unarchive", Access::Write, vec![vault()], &["vault"]),
        tool(
            "practices",
            Access::Read,
            vec![("name", text("practice name; leave out for the list"))],
            &[],
        ),
        tool("guide", Access::Read, vec![], &[]),
    ]
}

/// What a tool returns: plain text (the guide) or a JSON value.
pub enum Output {
    /// Text for the agent.
    Text(String),
    /// A structured result.
    Value(Json),
    /// The start result: its text is the opening status.
    Started(Json),
}

/// Runs one tool.
pub fn run(name: &str, args: &Json, env: Env<'_>, ctx: &Ctx<'_>) -> Result<Output> {
    let value = match name {
        "vault_list" => service::vault_list(env),
        "vault_info" => service::vault_info(env, args)?,
        "vault_open" => service::vault_open(env, args, ctx)?,
        "start" => {
            let mut started = service::start(env, args, ctx)?;
            if let Json::Object(map) = &mut started {
                map.insert("setup".into(), json!(guide::setup_reminder()));
            }
            return Ok(Output::Started(started));
        }
        "check" => service::check(env, args, ctx)?,
        "query" => service::query(env, args, ctx)?,
        "decide" => service::decide(env, args, ctx)?,
        "fact" => service::fact_set(env, args, ctx)?,
        "lesson" => service::lesson(env, args, ctx)?,
        "lesson_confirm" => service::lesson_confirm(env, args, ctx)?,
        "lesson_retract" => service::lesson_retract(env, args, ctx)?,
        "feedback" => service::feedback(env, args, ctx)?,
        "walk" => service::walk(env, args)?,
        "task" => service::task(env, args, ctx)?,
        "log" => service::log(env, args, ctx)?,
        "handoff" => service::handoff(env, args, ctx)?,
        "health" => service::health(env, args, ctx)?,
        "alias" => service::alias(env, args, ctx)?,
        "vault_set" => service::vault_set(env, args, ctx)?,
        "scope_add" => service::scope_add(env, args, ctx)?,
        "scope_close" => service::scope_close(env, args, ctx)?,
        "record_move_scope" => service::record_move_scope(env, args, ctx)?,
        "vault_archive" => service::vault_archive(env, args, ctx)?,
        "vault_unarchive" => service::vault_unarchive(env, args, ctx)?,
        "practices" => practices::get(args.get("name").and_then(Json::as_str))?,
        _ => return Ok(Output::Text(guide::text())),
    };
    Ok(Output::Value(value))
}
