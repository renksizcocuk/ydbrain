//! YDBrain MCP server: line-delimited JSON-RPC over stdio, no network. Agents learn the vault layout from the initialize
//! instructions (the guide) and work only through the vault-service verbs. The agent's name is `YDBRAIN_AGENT` when set,
//! otherwise the client name from initialize; it is never the owner.

use std::io::{BufRead, Write};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value as Json, json};
use ydbrain_core::error::VaultError;
use ydbrain_core::schema::OWNER;
use ydbrain_core::service::{Ctx, Env};
use ydbrain_core::{guide, practices};

use crate::tools::{self, Output};
use ydbrain_host::{self as place, Place};

/// Protocol versions this server speaks, newest first.
const SUPPORTED: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// The guide resource.
const GUIDE_URI: &str = "ydbrain://guide";
/// Prefix of the practice resources.
const PRACTICE_URI: &str = "ydbrain://practice/";
/// Name used when no valid agent name is given.
const DEFAULT_AGENT: &str = "agent";
/// Environment variable naming the agent.
const AGENT_ENV: &str = "YDBRAIN_AGENT";
/// The largest request line read (bytes); a longer one is refused, so no record text can grow without bound.
const MAX_REQUEST_BYTES: usize = 1_048_576;
/// JSON-RPC error codes.
const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INTERNAL_ERROR: i32 = -32603;
const RESOURCE_NOT_FOUND: i32 = -32002;

static AGENT_NAME: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::expect_used, reason = "a constant pattern")]
    let re = Regex::new(r"^[\p{L}\p{N} ._-]{1,40}$").expect("valid agent name pattern");
    re
});

/// The acting agent; an agent can never act as the owner.
fn actor_name(name: &str) -> String {
    let n = name.trim();
    if AGENT_NAME.is_match(n) && n.to_lowercase() != OWNER {
        n.to_string()
    } else {
        DEFAULT_AGENT.to_string()
    }
}

/// JSON pretty-printed with one space of indentation (the tool result text agents read).
fn pretty(value: &Json) -> String {
    let mut out = Vec::new();
    let mut writer = serde_json::Serializer::with_formatter(
        &mut out,
        serde_json::ser::PrettyFormatter::with_indent(b" "),
    );
    let written = serde::Serialize::serialize(value, &mut writer);
    if written.is_err() {
        return value.to_string();
    }
    String::from_utf8(out).unwrap_or_default()
}

fn error_text(e: &VaultError) -> String {
    // a window language pack key (board.error.*, files.*) is no code an agent acts on: say "error" instead
    let code = if e.code == "invalid_input" || e.code.contains('.') {
        "error"
    } else {
        e.code
    };
    let hint = e
        .hint
        .as_deref()
        .map(|h| format!("\nwhat to do: {h}"))
        .unwrap_or_default();
    let token = e
        .token
        .as_deref()
        .map(|t| format!("\nnew token: {t}"))
        .unwrap_or_default();
    format!("{code}: {}{hint}{token}", e.message)
}

/// The server's state between requests.
pub struct Server {
    agent: String,
    agent_from_env: bool,
    place: Place,
}

impl Server {
    /// A server for an install.
    pub fn new(place: Place) -> Self {
        let from_env = std::env::var(AGENT_ENV).ok();
        Self {
            agent: actor_name(from_env.as_deref().unwrap_or_default()),
            agent_from_env: from_env.is_some(),
            place,
        }
    }

    fn resources() -> Vec<(String, String, String, String)> {
        let mut out = vec![(
            GUIDE_URI.to_string(),
            "guide".to_string(),
            "How YDBrain vaults work".to_string(),
            guide::text(),
        )];
        out.extend(practices::all().into_iter().map(|p| {
            (
                format!("{PRACTICE_URI}{}", p.name),
                p.name,
                p.description,
                p.text,
            )
        }));
        out
    }

    fn call_tool(&self, name: &str, args: &Json) -> Json {
        let list = tools::tools();
        if !list.iter().any(|t| t.name == name) {
            let names = list.iter().map(|t| t.name).collect::<Vec<_>>().join(", ");
            return json!({"content": [{"type": "text", "text": format!("unknown tool: {name}. Tools: {names}")}], "isError": true});
        }
        let token = args.get("token").and_then(Json::as_str).map(str::to_string);
        let env = Env {
            vaults_root: &self.place.vaults,
            data_root: &self.place.data,
        };
        let ctx = Ctx {
            actor: &self.agent,
            token: token.as_deref(),
            clock: place::now(),
            budget: None,
        };
        match tools::run(name, args, env, &ctx) {
            Ok(Output::Text(text)) => json!({"content": [{"type": "text", "text": text}]}),
            Ok(Output::Started(result)) => {
                let field = |k: &str| {
                    result
                        .get(k)
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_string()
                };
                let text = format!(
                    "{}\n---\nsession token: {} (pass it to every write)\nsetup: {}",
                    field("context"),
                    field("token"),
                    field("setup")
                );
                json!({"content": [{"type": "text", "text": text}], "structuredContent": result})
            }
            Ok(Output::Value(value)) => {
                let structured = if value.is_array() {
                    json!({"items": value})
                } else {
                    value.clone()
                };
                json!({"content": [{"type": "text", "text": pretty(&value)}], "structuredContent": structured})
            }
            Err(e) => {
                json!({"content": [{"type": "text", "text": error_text(&e)}], "isError": true})
            }
        }
    }

    /// Handles one message; returns the reply to send, if any.
    pub fn handle(&mut self, msg: &Json) -> Option<Json> {
        let id = msg.get("id").cloned().unwrap_or(Json::Null);
        let is_request = !id.is_null();
        let params = msg.get("params").cloned().unwrap_or(Json::Null);
        let reply = |result: Json| Some(json!({"jsonrpc": "2.0", "id": id, "result": result}));
        let fail = |code: i32, message: String| {
            Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}))
        };
        match msg.get("method").and_then(Json::as_str).unwrap_or_default() {
            "initialize" => {
                if let Some(client) = params
                    .pointer("/clientInfo/name")
                    .and_then(Json::as_str)
                    .filter(|n| !n.is_empty())
                    && !self.agent_from_env
                {
                    self.agent = actor_name(client);
                }
                let requested = params
                    .get("protocolVersion")
                    .and_then(Json::as_str)
                    .unwrap_or_default();
                let version = if SUPPORTED.contains(&requested) {
                    requested
                } else {
                    SUPPORTED[0]
                };
                reply(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}, "resources": {}},
                    "serverInfo": {"name": "ydbrain", "title": "YDBrain", "version": ydbrain_core::VERSION},
                    "instructions": guide::text(),
                }))
            }
            "notifications/initialized" | "notifications/cancelled" => None,
            "ping" => reply(json!({})),
            "tools/list" => {
                let help = guide::verb_help();
                let list: Vec<Json> = tools::tools()
                    .into_iter()
                    .map(|t| {
                        let description = help.iter().find(|(n, _)| *n == t.name).map(|(_, h)| h.clone());
                        json!({"name": t.name, "description": description, "inputSchema": t.input_schema, "annotations": {"readOnlyHint": t.read_only, "destructiveHint": false, "openWorldHint": false}})
                    })
                    .collect();
                reply(json!({"tools": list}))
            }
            "tools/call" => {
                let name = params
                    .get("name")
                    .and_then(Json::as_str)
                    .unwrap_or("undefined");
                let args = params
                    .get("arguments")
                    .cloned()
                    .filter(Json::is_object)
                    .unwrap_or_else(|| json!({}));
                reply(self.call_tool(name, &args))
            }
            "resources/list" => {
                let list: Vec<Json> = Self::resources().into_iter().map(|(uri, name, title, _)| json!({"uri": uri, "name": name, "title": title, "mimeType": "text/markdown"})).collect();
                reply(json!({"resources": list}))
            }
            "resources/read" => {
                let uri = params.get("uri").and_then(Json::as_str).unwrap_or_default();
                match Self::resources().into_iter().find(|r| r.0 == uri) {
                    Some((uri, _, _, text)) => reply(
                        json!({"contents": [{"uri": uri, "mimeType": "text/markdown", "text": text}]}),
                    ),
                    None => {
                        let shown = params.get("uri").map_or_else(
                            || "undefined".to_string(),
                            |u| u.as_str().map_or_else(|| u.to_string(), str::to_string),
                        );
                        fail(RESOURCE_NOT_FOUND, format!("resource not found: {shown}"))
                    }
                }
            }
            method if is_request => fail(METHOD_NOT_FOUND, format!("method not found: {method}")),
            _ => None,
        }
    }
}

/// Serves requests from stdin until it closes.
pub fn serve(place: Place) -> std::io::Result<()> {
    let mut server = Server::new(place);
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for bytes in stdin.lock().split(b'\n') {
        let bytes = bytes?;
        if bytes.len() > MAX_REQUEST_BYTES {
            writeln!(
                stdout,
                "{}",
                json!({"jsonrpc": "2.0", "id": null, "error": {"code": INVALID_REQUEST, "message": "request too large"}})
            )?;
            stdout.flush()?;
            continue;
        }
        // a line that is not UTF-8 is answered as unparsable instead of ending the server
        let text = String::from_utf8_lossy(&bytes);
        let line = text.trim();
        if line.is_empty() {
            continue;
        }
        let out = match serde_json::from_str::<Json>(line) {
            Ok(msg) => match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| server.handle(&msg))) {
                Ok(reply) => reply,
                Err(_) => msg.get("id").map(|id| json!({"jsonrpc": "2.0", "id": id, "error": {"code": INTERNAL_ERROR, "message": "internal error"}})),
            },
            Err(_) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": PARSE_ERROR, "message": "parse error"}})),
        };
        if let Some(reply) = out {
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
