//! The brain view (`#beyinview`): a vault's status, decisions, registry, lesson cards, the agents' inbox, health,
//! vault settings and the agent guide. The owner works through the same engine verbs the agents use (two doors,
//! one engine). The markup is built from escaped text in one place per section, with one click handler for the view.

use std::collections::{HashMap, HashSet};

use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value as Json, json};
use ydbrain_i18n::escape_html as esc;

use crate::engine::{self, EngineError};
use crate::store::{Answer, ModalKind, Store, use_store};

/// The view's tabs, in order, by their `data-tab` names.
const TABS: [&str; 8] = [
    "status",
    "decisions",
    "registry",
    "cards",
    "inbox",
    "health",
    "vault",
    "guide",
];
/// Decision list filters.
const FILTERS: [&str; 5] = ["accepted", "proposed", "negative", "stale", "all"];
/// Verdicts a new decision may carry.
const VERDICTS: [&str; 4] = ["approved", "chosen", "rejected", "retired"];
/// Vault types the owner may pick.
const VAULT_TYPES: [&str; 3] = ["project", "ongoing", "shared"];
/// Characters of an agent's quote shown in the inbox.
const QUOTE_CHARS: usize = 140;
/// Characters of a timestamp shown (`YYYY-MM-DD HH:MM`).
const STAMP_CHARS: usize = 16;
/// Characters of a date shown.
const DATE_CHARS: usize = 10;

/// A question the brain view asks through the modal box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrainAsk {
    /// The name of a new vault.
    NewVault,
    /// Why a card is retracted.
    Retract(String, String),
    /// The name of a new scope.
    ScopeName(String),
    /// The path patterns of a new scope.
    ScopePatterns(String, String),
    /// Why a vault is archived.
    Archive(String),
}

/// What the brain view shows, kept while the window is open.
#[derive(Debug, Clone, Copy)]
pub struct BrainState {
    vault: RwSignal<Option<String>>,
    scope: RwSignal<Option<String>>,
    tab: RwSignal<&'static str>,
    filter: RwSignal<&'static str>,
    expanded: RwSignal<HashSet<String>>,
    card: RwSignal<Option<String>>,
    rev: RwSignal<u64>,
    tokens: StoredValue<HashMap<String, String>>,
}

impl BrainState {
    /// A state on the status tab.
    pub fn new() -> Self {
        Self {
            vault: RwSignal::new(None),
            scope: RwSignal::new(None),
            tab: RwSignal::new("status"),
            filter: RwSignal::new("accepted"),
            expanded: RwSignal::new(HashSet::new()),
            card: RwSignal::new(None),
            rev: RwSignal::new(0),
            tokens: StoredValue::new(HashMap::new()),
        }
    }

    fn redraw(self) {
        self.rev.update(|r| *r += 1);
    }
}

fn use_brain() -> BrainState {
    use_context::<BrainState>()
        .unwrap_or_else(|| unreachable!("the brain state is provided at the root"))
}

fn text(v: &Json) -> String {
    v.as_str().map_or_else(
        || {
            if v.is_null() {
                String::new()
            } else {
                v.to_string()
            }
        },
        str::to_string,
    )
}

fn first_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// A health finding in the interface language, from its code and the records it concerns (the engine's own
/// sentence only for a code no pack knows).
fn issue_text(store: Store, issue: &Json) -> String {
    let key = format!("health.issue.{}", text(&issue["code"]));
    let ids = issue["ids"]
        .as_array()
        .map(|a| a.iter().map(text).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    let translated = store.tp(&key, &json!({"ids": ids}));
    if translated == key {
        text(&issue["message"])
    } else {
        translated
    }
}

/// A label for an engine value in the interface language (falls back to the value).
fn label(store: Store, kind: &str, value: &str) -> String {
    let key = format!("{kind}.{value}");
    let t = store.t(&key);
    if t == key { value.to_string() } else { t }
}

async fn markdown(store: Store, source: &str) -> String {
    let lang = store.tr.with_value(|t| t.tag().to_string());
    engine::call_as::<String>("note_render", json!({"text": source, "lang": lang}))
        .await
        .unwrap_or_else(|_| format!("<pre>{}</pre>", esc(source)))
}

/// A session token for a vault and scope, started once and reused.
async fn token(brain: BrainState, vault: &str, scope: Option<&str>) -> Result<String, EngineError> {
    let key = format!("{vault}|{}", scope.unwrap_or_default());
    if let Some(t) = brain.tokens.with_value(|m| m.get(&key).cloned()) {
        return Ok(t);
    }
    let started = engine::call_with(
        "start",
        json!({"vault": vault, "scope": scope}),
        json!({"actor": "owner"}),
    )
    .await?;
    let t = text(&started["token"]);
    brain.tokens.update_value(|m| {
        m.insert(key, t.clone());
    });
    Ok(t)
}

/// Writes to a vault as the owner with a session token; a changed-decisions error renews the token. The view is
/// redrawn either way, and an error is shown.
async fn write(
    store: Store,
    brain: BrainState,
    verb: &str,
    args: Json,
    vault: Option<String>,
) -> Option<Json> {
    let (vault, scope) = match vault {
        Some(v) => (v, None),
        None => (brain.vault.get_untracked()?, brain.scope.get_untracked()),
    };
    let result = match token(brain, &vault, scope.as_deref()).await {
        Ok(t) => engine::call_with(verb, args, json!({"actor": "owner", "token": t})).await,
        Err(e) => Err(e),
    };
    brain.redraw();
    match result {
        Ok(r) => Some(r),
        Err(e) => {
            if e.code == "decisions_changed"
                && let Some(t) = e.token.clone()
            {
                brain.tokens.update_value(|m| {
                    m.insert(format!("{vault}|{}", scope.unwrap_or_default()), t);
                });
            }
            store.toast(e.text(store));
            None
        }
    }
}

fn badges(store: Store, d: &Json) -> String {
    let status = text(&d["status"]);
    let verdict = text(&d["verdict"]);
    let mut out = format!(
        "<span class=\"brain-badge brain-{}\">{}</span>",
        esc(&status),
        esc(&label(store, "record.status", &status))
    );
    if !verdict.is_empty() {
        out += &format!(
            "<span class=\"brain-badge brain-v-{}\">{}</span>",
            esc(&verdict),
            esc(&label(store, "record.verdict", &verdict))
        );
    }
    if d["confirmed"] == Json::Bool(false) {
        out += &format!(
            "<span class=\"brain-badge brain-waiting\">{}</span>",
            esc(&store.t("brain.awaiting"))
        );
    }
    if d["pinned"] == Json::Bool(true) {
        out += "<span class=\"brain-badge\">📌</span>";
    }
    if d["tampered"] == Json::Bool(true) {
        out += &format!(
            "<span class=\"brain-badge brain-refused\">{}</span>",
            esc(&store.t("brain.tampered"))
        );
    }
    out
}

/// Everything one drawing of the view needs, read from the engine.
#[derive(Debug, Clone, Default)]
struct Snapshot {
    vaults: Vec<Json>,
    inbox: Vec<Json>,
    body: String,
}

async fn decisions_html(store: Store, brain: BrainState, snap: &Json) -> String {
    let filter = brain.filter.get_untracked();
    let expanded = brain.expanded.get_untracked();
    let mut list: Vec<&Json> = snap["decisions"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    list.retain(|d| {
        let (status, verdict) = (text(&d["status"]), text(&d["verdict"]));
        match filter {
            "all" => true,
            "negative" => status == "accepted" && (verdict == "rejected" || verdict == "retired"),
            "stale" => matches!(status.as_str(), "superseded" | "deprecated" | "rejected"),
            other => status == other,
        }
    });
    list.reverse();
    let verdicts: String = VERDICTS
        .iter()
        .map(|v| {
            format!(
                "<option value=\"{v}\">{}</option>",
                esc(&label(store, "record.verdict", v))
            )
        })
        .collect();
    let mut h = format!(
        "<details class=\"brain-form\"><summary>{}</summary><div class=\"brain-grid\"><input name=\"title\" placeholder=\"{}\"><input name=\"subject\" placeholder=\"{}\"><select name=\"verdict\"><option value=\"\">{}</option>{verdicts}</select><input name=\"supersedes\" placeholder=\"{}\"><textarea name=\"body\" rows=\"3\" placeholder=\"{}\"></textarea><button class=\"brain-save\">{}</button></div></details>",
        esc(&store.t("decision.new")),
        esc(&store.t("decision.title_ph")),
        esc(&store.t("decision.subject_ph")),
        esc(&store.t("decision.no_verdict")),
        esc(&store.t("decision.supersedes_ph")),
        esc(&store.t("decision.body_ph")),
        esc(&store.t("common.save")),
    );
    h += "<div class=\"brain-filter\">";
    for f in FILTERS {
        h += &format!(
            "<a data-filter=\"{f}\" class=\"{}\">{}</a>",
            if f == filter { "on" } else { "" },
            esc(&store.t(&format!("decision.filter.{f}")))
        );
    }
    h += "</div>";
    if list.is_empty() {
        return h + &format!(
            "<p class=\"mu\">{}</p>",
            esc(&store.t("decision.none_here"))
        );
    }
    for d in list {
        let id = text(&d["id"]);
        let subject = text(&d["subject"]);
        let mut meta = badges(store, d);
        if !subject.is_empty() {
            meta += &format!(
                " {}",
                esc(&store.tp("decision.subject", &json!({"subject": subject})))
            );
        }
        meta += &format!(
            " · {} · {}",
            esc(&text(&d["recorded_by"])),
            esc(&first_chars(
                &text(&d["updated_at"]).replace('T', " "),
                STAMP_CHARS
            ))
        );
        if !text(&d["supersedes"]).is_empty() {
            meta += &format!(
                " · {}",
                esc(&store.tp("decision.replaces", &json!({"id": text(&d["supersedes"])})))
            );
        }
        if !text(&d["superseded_by"]).is_empty() {
            meta += &format!(
                " · {}",
                esc(&store.tp(
                    "decision.replaced_by",
                    &json!({"id": text(&d["superseded_by"])})
                ))
            );
        }
        let body = if expanded.contains(&id) {
            let source = text(&d["body"]);
            let source = if source.is_empty() {
                format!("_{}_", store.t("decision.no_body"))
            } else {
                source
            };
            format!(
                "<div class=\"brain-md brain-content\">{}</div>",
                markdown(store, &source).await
            )
        } else {
            String::new()
        };
        let actions = if text(&d["status"]) == "accepted" {
            let pin = if d["pinned"] == Json::Bool(true) {
                "decision.unpin"
            } else {
                "decision.pin"
            };
            format!(
                "<button data-pin=\"{}\">{}</button><button data-deprecate=\"{}\">{}</button>",
                esc(&id),
                esc(&store.t(pin)),
                esc(&id),
                esc(&store.t("decision.deprecate"))
            )
        } else {
            String::new()
        };
        h += &format!(
            "<div class=\"settings-item brain-decision\" data-id=\"{}\"><div class=\"settings-info\"><div class=\"settings-name\"><a class=\"brain-open\">{} · {}</a></div><div class=\"settings-desc\">{meta}</div>{body}</div><div class=\"settings-control\">{actions}</div></div>",
            esc(&id),
            esc(&id),
            esc(&text(&d["title"]))
        );
    }
    h
}

fn registry_html(store: Store, state: &Json) -> String {
    let rows = state["registry"].as_array().cloned().unwrap_or_default();
    let facts: Vec<Json> = state["snap"]["facts"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|f| f["status"] == "active")
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let head = |keys: &[&str]| {
        keys.iter()
            .map(|k| format!("<th>{}</th>", esc(&store.t(k))))
            .collect::<String>()
    };
    let mut h = format!("<h3>{}</h3>", esc(&store.t("registry.subjects")));
    if rows.is_empty() {
        h += &format!(
            "<p class=\"mu\">{}</p>",
            esc(&store.t("registry.no_subjects"))
        );
    } else {
        h += &format!(
            "<table class=\"brain-table\"><tr>{}</tr>",
            head(&[
                "registry.subject",
                "registry.verdict",
                "registry.decision",
                "registry.title",
                "registry.confirmed"
            ])
        );
        for r in &rows {
            let verdict = text(&r["verdict"]);
            let shown = if verdict.is_empty() {
                "—".to_string()
            } else {
                label(store, "record.verdict", &verdict)
            };
            let confirmed = if r["confirmed"] == Json::Bool(true) {
                "✓".to_string()
            } else {
                esc(&store.t("registry.waiting"))
            };
            h += &format!(
                "<tr><td>{}</td><td><span class=\"brain-badge brain-v-{}\">{}</span></td><td>{}</td><td>{}</td><td>{confirmed}</td></tr>",
                esc(&text(&r["subject"])),
                esc(&verdict),
                esc(&shown),
                esc(&text(&r["id"])),
                esc(&text(&r["title"]))
            );
        }
        h += "</table>";
    }
    h += &format!("<h3>{}</h3>", esc(&store.t("registry.facts")));
    if facts.is_empty() {
        h += &format!("<p class=\"mu\">{}</p>", esc(&store.t("registry.no_facts")));
    } else {
        h += &format!(
            "<table class=\"brain-table\"><tr>{}</tr>",
            head(&[
                "registry.key",
                "registry.value",
                "registry.record",
                "registry.verified"
            ])
        );
        for f in &facts {
            h += &format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(&text(&f["key"])),
                esc(&text(&f["value"])),
                esc(&text(&f["id"])),
                esc(&first_chars(&text(&f["verified_at"]), DATE_CHARS))
            );
        }
        h += "</table>";
    }
    h
}

fn inbox_html(store: Store, inbox: &[Json]) -> String {
    if inbox.is_empty() {
        return format!("<p class=\"mu\">{}</p>", esc(&store.t("inbox.empty")));
    }
    let mut h = format!("<p class=\"mu\">{}</p>", esc(&store.t("inbox.intro")));
    for d in inbox {
        let id = esc(&text(&d["id"]));
        let subject = text(&d["subject"]);
        let quote = text(&d["source_quote"]);
        let mut meta = badges(store, d);
        if !subject.is_empty() {
            meta += &format!(
                " {}",
                esc(&store.tp("decision.subject", &json!({"subject": subject})))
            );
        }
        meta += &format!(" · {}", esc(&text(&d["recorded_by"])));
        if !quote.is_empty() {
            meta += &format!(" · \"{}\"", esc(&first_chars(&quote, QUOTE_CHARS)));
        }
        let button = |action: &str, key: &str| {
            format!(
                "<button data-inbox-action=\"{action}\" data-id=\"{id}\">{}</button>",
                esc(&store.t(key))
            )
        };
        let actions = if text(&d["kind"]) == "proposal" {
            button("accept", "inbox.accept") + &button("reject", "inbox.reject")
        } else if text(&d["status"]) == "accepted" {
            button("confirm", "inbox.confirm") + &button("deprecate", "inbox.withdraw")
        } else {
            button("confirm", "inbox.confirm")
        };
        h += &format!(
            "<div class=\"settings-item\" data-vault=\"{}\"><div class=\"settings-info\"><div class=\"settings-name\">{} · {id} · {}</div><div class=\"settings-desc\">{meta}</div></div><div class=\"settings-control\">{actions}</div></div>",
            esc(&text(&d["vault"])),
            esc(&text(&d["vault"])),
            esc(&text(&d["title"]))
        );
    }
    h
}

fn card_link(store: Store, l: &Json) -> String {
    let reason = text(&l["reason"]);
    let reason = if reason.is_empty() {
        String::new()
    } else {
        format!(" <span class=\"mu\">({})</span>", esc(&reason))
    };
    format!(
        "<div class=\"brain-link\"><span class=\"brain-badge\">{}</span> <a data-card=\"{}\">{} · {}</a>{reason}</div>",
        esc(&label(store, "card.link", &text(&l["type"]))),
        esc(&text(&l["id"])),
        esc(&text(&l["id"])),
        esc(&text(&l["title"]))
    )
}

async fn cards_html(store: Store, brain: BrainState, state: &Json) -> String {
    if let Some(card) = brain.card.get_untracked() {
        let vault = brain.vault.get_untracked().unwrap_or_default();
        let w = match engine::call("walk", json!({"vault": vault, "id": card})).await {
            Ok(w) => w,
            Err(e) => {
                brain.card.set(None);
                return format!("<p class=\"brain-error\">{}</p>", esc(&e.text(store)));
            }
        };
        let list = |items: &Json| -> String {
            let all: Vec<String> = items
                .as_array()
                .map(|a| a.iter().map(|l| card_link(store, l)).collect())
                .unwrap_or_default();
            if all.is_empty() {
                format!("<p class=\"mu\">{}</p>", esc(&store.t("common.none_dot")))
            } else {
                all.concat()
            }
        };
        let subjects: Vec<String> = w["subjects"]
            .as_array()
            .map(|a| a.iter().map(text).collect())
            .unwrap_or_default();
        let sources: Vec<String> = w["sources"]
            .as_array()
            .map(|a| a.iter().map(|s| esc(&text(s))).collect())
            .unwrap_or_default();
        let meta = store.tp("cards.meta", &json!({"subjects": subjects.join(", "), "count": w["confirmations"].as_u64().unwrap_or(0), "last": first_chars(&text(&w["last_confirmed"]).replace('T', " "), STAMP_CHARS)}));
        let retract = if text(&w["status"]) == "active" {
            format!(
                "<p><button data-card-undo=\"{}\">{}</button></p>",
                esc(&text(&w["id"])),
                esc(&store.t("cards.retract"))
            )
        } else {
            String::new()
        };
        return format!(
            "<p><a data-card=\"\">← {}</a></p><h3>{} · {}</h3><div class=\"settings-desc\"><span class=\"brain-badge\">{}</span> {}</div><div class=\"brain-md brain-content\">{}</div><h4>{}</h4><div class=\"mu\">{}</div><h4>{}</h4>{}<h4>{}</h4>{}{retract}",
            esc(&store.t("cards.index")),
            esc(&text(&w["id"])),
            esc(&text(&w["title"])),
            esc(&label(store, "card.status", &text(&w["status"]))),
            esc(&meta),
            markdown(store, &text(&w["body"])).await,
            esc(&store.t("cards.sources")),
            sources.join("<br>"),
            esc(&store.t("cards.links")),
            list(&w["links"]),
            esc(&store.t("cards.backlinks")),
            list(&w["backlinks"]),
        );
    }
    let mut active: Vec<&Json> = state["snap"]["cards"]
        .as_array()
        .map(|a| a.iter().filter(|c| c["status"] == "active").collect())
        .unwrap_or_default();
    if active.is_empty() {
        return format!("<p class=\"mu\">{}</p>", esc(&store.t("cards.none")));
    }
    active.reverse();
    let mut h = format!("<h3>{}</h3>", esc(&store.t("cards.index")));
    for entry in state["lesson_register"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let cards: Vec<String> = entry[1]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|k| {
                        format!(
                            "<a data-card=\"{}\">{} · {}</a>",
                            esc(&text(&k["id"])),
                            esc(&text(&k["id"])),
                            esc(&text(&k["title"]))
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        h += &format!(
            "<div class=\"settings-item\"><div class=\"settings-info\"><div class=\"settings-name\">{}</div><div class=\"settings-desc\">{}</div></div></div>",
            esc(&text(&entry[0])),
            cards.join("<br>")
        );
    }
    h += &format!(
        "<h3>{}</h3>",
        esc(&store.tp("cards.all", &json!({"count": active.len()})))
    );
    for c in active {
        let subjects: Vec<String> = c["subjects"]
            .as_array()
            .map(|a| a.iter().map(text).collect())
            .unwrap_or_default();
        h += &format!(
            "<div class=\"brain-link\"><a data-card=\"{}\">{} · {}</a> <span class=\"mu\">{}</span></div>",
            esc(&text(&c["id"])),
            esc(&text(&c["id"])),
            esc(&text(&c["title"])),
            esc(&subjects.join(", "))
        );
    }
    h
}

fn health_html(store: Store, issues: &[Json]) -> String {
    if issues.is_empty() {
        return format!("<p class=\"mu\">{}</p>", esc(&store.t("health.none")));
    }
    let repair = if issues.iter().any(|x| x["code"] == "half_superseded") {
        format!(
            "<p><button class=\"brain-repair\">{}</button></p>",
            esc(&store.t("health.repair"))
        )
    } else {
        String::new()
    };
    let rows: String = issues
        .iter()
        .map(|x| {
            let level = text(&x["level"]);
            format!("<div class=\"settings-item\"><div class=\"settings-info\"><div class=\"settings-name\"><span class=\"brain-badge brain-level-{}\">{}</span> {}</div></div></div>", esc(&level), esc(&store.t(&format!("health.level.{level}"))), esc(&issue_text(store, x)))
        })
        .collect();
    repair + &rows
}

fn vault_settings_html(store: Store, v: &Json) -> String {
    let archived = text(&v["type"]) == "archived";
    let off = if archived { " disabled" } else { "" };
    let kind = text(&v["type"]);
    let types: String = VAULT_TYPES
        .iter()
        .map(|t| {
            format!(
                "<option value=\"{t}\"{}>{}</option>",
                if *t == kind { " selected" } else { "" },
                esc(&label(store, "vault.type", t))
            )
        })
        .collect();
    let joined = |key: &str| {
        v[key]
            .as_array()
            .map(|a| a.iter().map(text).collect::<Vec<_>>().join(", "))
            .unwrap_or_default()
    };
    let input = |name: &str, ph: &str, value: &str| {
        format!(
            "<input name=\"{name}\" placeholder=\"{}\" value=\"{}\"{off}>",
            esc(&store.t(ph)),
            esc(value)
        )
    };
    let scopes: String = v["scopes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|s| {
            let name = text(&s["name"]);
            let closed = if s["state"] == "closed" { format!(" <span class=\"brain-badge\">{}</span>", esc(&store.t("scope.closed"))) } else { String::new() };
            let paths = s["paths"].as_array().map(|a| a.iter().map(text).collect::<Vec<_>>().join(", ")).filter(|p| !p.is_empty()).unwrap_or_else(|| store.t("scope.no_patterns"));
            let close = if s["state"] == "open" && !archived { format!("<button data-scope-close=\"{}\">{}</button>", esc(&name), esc(&store.t("common.close"))) } else { String::new() };
            format!("<div class=\"settings-item\"><div class=\"settings-info\"><div class=\"settings-name\">{}{closed}</div><div class=\"settings-desc\">{}</div></div><div class=\"settings-control\">{close}</div></div>", esc(&name), esc(&paths))
        })
        .collect();
    let mut h = String::new();
    if archived {
        let reason = text(&v["archived"]["reason"]);
        let reason = if reason.is_empty() {
            String::new()
        } else {
            format!(" ({})", esc(&reason))
        };
        h += &format!(
            "<p class=\"brain-error\">{}{reason}</p><p><button class=\"brain-unarchive\">{}</button></p>",
            esc(&store.t("error.archived")),
            esc(&store.t("vault.unarchive"))
        );
    }
    h += &format!(
        "<div class=\"brain-grid brain-vault-form\"><label>{} <select name=\"type\"{off}>{types}</select></label><span class=\"mu\">{}</span>{}{}{}{}{}{}</div>",
        esc(&store.t("vault.type_label")),
        esc(&store.t("vault.type_help")),
        input("goal", "vault.goal_ph", &text(&v["goal"])),
        input("end_condition", "vault.end_ph", &text(&v["end_condition"])),
        input("subjects", "vault.subjects_ph", &joined("subjects")),
        input(
            "shared_vaults",
            "vault.resources_ph",
            &joined("shared_vaults")
        ),
        input(
            "project_folder",
            "vault.folder_ph",
            &text(&v["project_folder"])
        ),
        if archived {
            String::new()
        } else {
            format!(
                "<button class=\"brain-vault-save\">{}</button>",
                esc(&store.t("common.save"))
            )
        },
    );
    h += &format!("<h3>{}</h3>", esc(&store.t("scope.title")));
    h += &if scopes.is_empty() {
        format!("<p class=\"mu\">{}</p>", esc(&store.t("scope.none")))
    } else {
        scopes
    };
    if !archived {
        h += &format!(
            "<p><button class=\"brain-scope-add\">+ {}</button></p><h3>{}</h3><p class=\"mu\">{}</p><p><button class=\"brain-archive\">{}</button></p>",
            esc(&store.t("scope.add")),
            esc(&store.t("vault.type.archived")),
            esc(&store.t("vault.archive_help")),
            esc(&store.t("vault.archive"))
        );
    }
    h
}

/// Reads everything the current tab needs and builds its markup.
async fn read(store: Store, brain: BrainState) -> Snapshot {
    let vaults: Vec<Json> = engine::call("vault_list", json!({}))
        .await
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let names: Vec<String> = vaults.iter().map(|v| text(&v["name"])).collect();
    if brain
        .vault
        .get_untracked()
        .is_none_or(|v| !names.contains(&v))
    {
        brain.vault.set(names.first().cloned());
    }
    let inbox: Vec<Json> = engine::call("inbox", json!({}))
        .await
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let tab = brain.tab.get_untracked();
    let body = if tab == "guide" {
        let guide = engine::call_as::<String>("guide", json!({}))
            .await
            .unwrap_or_default();
        let recipes = engine::call_as::<String>("connect_recipes", json!({}))
            .await
            .unwrap_or_default();
        format!(
            "<div class=\"brain-md\">{}</div>",
            markdown(store, &format!("{guide}\n\n{recipes}")).await
        )
    } else if tab == "inbox" {
        inbox_html(store, &inbox)
    } else if let Some(vault) = brain.vault.get_untracked() {
        let scope = brain.scope.get_untracked();
        match engine::call("state", json!({"vault": vault, "scope": scope})).await {
            Err(e) => format!("<p class=\"brain-error\">{}</p>", esc(&e.text(store))),
            Ok(state) => match tab {
                "status" => format!(
                    "<div class=\"brain-md\">{}</div>",
                    markdown(store, &text(&state["status"]["text"])).await
                ),
                "decisions" => decisions_html(store, brain, &state["snap"]).await,
                "registry" => registry_html(store, &state),
                "cards" => cards_html(store, brain, &state).await,
                "health" => health_html(
                    store,
                    state["health"].as_array().map_or(&[][..], Vec::as_slice),
                ),
                _ => match engine::call("vault_info", json!({"vault": vault})).await {
                    Ok(info) => vault_settings_html(store, &info),
                    Err(e) => format!("<p class=\"brain-error\">{}</p>", esc(&e.text(store))),
                },
            },
        }
    } else {
        format!("<p class=\"mu\">{}</p>", esc(&store.t("brain.no_vault")))
    };
    Snapshot {
        vaults,
        inbox,
        body,
    }
}

/// Carries out an answer to one of the view's questions.
pub fn on_answer(store: Store, ask: BrainAsk, answer: &str) {
    let brain = use_context::<BrainState>().unwrap_or_else(BrainState::new);
    let answer = answer.trim().to_string();
    spawn_local(async move {
        match ask {
            BrainAsk::NewVault => {
                if let Some(opened) = crate::files::open_vault(store, &answer).await {
                    brain.vault.set(Some(opened.name));
                    brain.tab.set("status");
                    brain.redraw();
                }
            }
            BrainAsk::Retract(vault, id) if !answer.is_empty() => {
                write(
                    store,
                    brain,
                    "lesson_retract",
                    json!({"vault": vault, "id": id, "reason": answer}),
                    Some(vault.clone()),
                )
                .await;
            }
            BrainAsk::ScopeName(vault) if !answer.is_empty() => {
                store.modal.set(Some(ModalKind::Ask {
                    prompt: store.t("scope.patterns_ask"),
                    initial: String::new(),
                    then: Answer::Brain(BrainAsk::ScopePatterns(vault, answer)),
                }));
            }
            BrainAsk::ScopePatterns(vault, name) => {
                let paths: Vec<String> = answer
                    .split(',')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect();
                write(
                    store,
                    brain,
                    "scope_add",
                    json!({"vault": vault, "name": name, "paths": paths}),
                    Some(vault.clone()),
                )
                .await;
            }
            BrainAsk::Archive(vault) => match engine::call_with(
                "vault_archive",
                json!({"vault": vault, "reason": answer}),
                json!({"actor": "owner"}),
            )
            .await
            {
                Ok(_) => {
                    store.toast(store.t("vault.archived"));
                    brain.redraw();
                }
                Err(e) => store.toast(e.text(store)),
            },
            _ => {}
        }
    });
}

fn ask(store: Store, prompt_key: &str, then: BrainAsk) {
    store.modal.set(Some(ModalKind::Ask {
        prompt: store.t(prompt_key),
        initial: String::new(),
        then: Answer::Brain(then),
    }));
}

/// The value of a named field in the view's form (empty when missing).
fn field(root: &web_sys::Element, name: &str) -> String {
    use wasm_bindgen::JsCast;
    root.query_selector(&format!("[name=\"{name}\"]"))
        .ok()
        .flatten()
        .map(|el| {
            if let Some(i) = el.dyn_ref::<web_sys::HtmlInputElement>() {
                i.value()
            } else if let Some(s) = el.dyn_ref::<web_sys::HtmlSelectElement>() {
                s.value()
            } else if let Some(t) = el.dyn_ref::<web_sys::HtmlTextAreaElement>() {
                t.value()
            } else {
                String::new()
            }
        })
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn list_of(s: &str) -> Vec<String> {
    s.split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

async fn save_decision(store: Store, brain: BrainState, root: web_sys::Element) {
    let (title, subject) = (field(&root, "title"), field(&root, "subject"));
    if title.is_empty() || subject.is_empty() {
        store.toast(store.t("decision.need_title_subject"));
        return;
    }
    let vault = brain.vault.get_untracked().unwrap_or_default();
    let mut args = json!({"vault": vault, "action": "record", "title": title, "subject": subject, "body": field(&root, "body")});
    for key in ["verdict", "supersedes"] {
        let value = field(&root, key);
        if !value.is_empty() {
            args[key] = json!(value);
        }
    }
    if let Some(r) = write(store, brain, "decide", args, None).await {
        let key = if text(&r["supersedes"]).is_empty() {
            "decision.saved"
        } else {
            "decision.saved_replacing"
        };
        store.toast(store.tp(
            key,
            &json!({"id": text(&r["id"]), "old": text(&r["supersedes"])}),
        ));
    }
}

async fn save_vault(store: Store, brain: BrainState, root: web_sys::Element) {
    let vault = brain.vault.get_untracked().unwrap_or_default();
    let Ok(info) = engine::call("vault_info", json!({"vault": vault})).await else {
        return;
    };
    let mut patch = json!({"vault": vault, "subjects": list_of(&field(&root, "subjects")), "shared_vaults": list_of(&field(&root, "shared_vaults"))});
    let kind = field(&root, "type");
    if !kind.is_empty() && kind != text(&info["type"]) {
        patch["type"] = json!(kind);
    }
    let project = patch["type"]
        .as_str()
        .map_or_else(|| text(&info["type"]), str::to_string)
        == "project";
    if project {
        patch["goal"] = json!(field(&root, "goal"));
        patch["end_condition"] = json!(field(&root, "end_condition"));
    } else {
        for key in ["goal", "end_condition"] {
            if !text(&info[key]).is_empty() {
                patch[key] = json!("");
            }
        }
    }
    let folder = field(&root, "project_folder");
    if !folder.is_empty() && folder != text(&info["project_folder"]) {
        patch["project_folder"] = json!(folder);
    }
    if write(store, brain, "vault_set", patch, None)
        .await
        .is_some()
    {
        store.toast(store.t("vault.settings_saved"));
    }
}

/// One click handler for the whole view (its markup is rebuilt on every change).
fn on_click(store: Store, brain: BrainState, e: &ev::MouseEvent) {
    use wasm_bindgen::JsCast;
    let Some(target) = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    let closest = |sel: &str| target.closest(sel).ok().flatten();
    let attr = |name: &str| target.get_attribute(name);
    let root = closest("#brain-view");
    if closest("[data-x]").is_some() {
        store.view.set(None);
    } else if let Some(tab) = closest("[data-tab]").and_then(|t| t.get_attribute("data-tab")) {
        brain
            .tab
            .set(TABS.into_iter().find(|t| *t == tab).unwrap_or("status"));
        brain.redraw();
    } else if let Some(f) = closest("[data-filter]").and_then(|t| t.get_attribute("data-filter")) {
        brain
            .filter
            .set(FILTERS.into_iter().find(|x| *x == f).unwrap_or("accepted"));
        brain.redraw();
    } else if closest(".brain-open").is_some() {
        if let Some(id) = closest("[data-id]").and_then(|t| t.get_attribute("data-id")) {
            brain.expanded.update(|s| {
                if !s.remove(&id) {
                    s.insert(id);
                }
            });
            brain.redraw();
        }
    } else if closest(".brain-new").is_some() {
        ask(store, "vault.new_ask", BrainAsk::NewVault);
    } else if closest(".brain-save").is_some() {
        if let Some(r) = root {
            spawn_local(save_decision(store, brain, r));
        }
    } else if closest(".brain-vault-save").is_some() {
        if let Some(r) = root {
            spawn_local(save_vault(store, brain, r));
        }
    } else if closest(".brain-repair").is_some() {
        let vault = brain.vault.get_untracked();
        spawn_local(async move {
            write(
                store,
                brain,
                "health",
                json!({"vault": vault, "repair": true}),
                None,
            )
            .await;
        });
    } else if let Some(id) = attr("data-pin") {
        let vault = brain.vault.get_untracked().unwrap_or_default();
        spawn_local(async move {
            let pinned = engine::call("query", json!({"vault": vault, "id": id}))
                .await
                .ok()
                .is_some_and(|q| q["results"][0]["pinned"] == Json::Bool(true));
            let action = if pinned { "unpin" } else { "pin" };
            write(
                store,
                brain,
                "decide",
                json!({"vault": vault, "action": action, "id": id}),
                None,
            )
            .await;
        });
    } else if let Some(id) = attr("data-deprecate") {
        let vault = brain.vault.get_untracked().unwrap_or_default();
        spawn_local(async move {
            write(
                store,
                brain,
                "decide",
                json!({"vault": vault, "action": "deprecate", "id": id}),
                None,
            )
            .await;
        });
    } else if let Some(action) = attr("data-inbox-action") {
        let id = attr("data-id").unwrap_or_default();
        let vault = closest("[data-vault]")
            .and_then(|v| v.get_attribute("data-vault"))
            .unwrap_or_default();
        spawn_local(async move {
            write(
                store,
                brain,
                "decide",
                json!({"vault": vault, "action": action, "id": id}),
                Some(vault.clone()),
            )
            .await;
        });
    } else if let Some(card) = attr("data-card") {
        brain.card.set(Some(card).filter(|c| !c.is_empty()));
        brain.redraw();
    } else if let Some(id) = attr("data-card-undo") {
        ask(
            store,
            "cards.retract_ask",
            BrainAsk::Retract(brain.vault.get_untracked().unwrap_or_default(), id),
        );
    } else if let Some(name) = attr("data-scope-close") {
        let vault = brain.vault.get_untracked().unwrap_or_default();
        spawn_local(async move {
            write(
                store,
                brain,
                "scope_close",
                json!({"vault": vault, "name": name}),
                None,
            )
            .await;
        });
    } else if closest(".brain-scope-add").is_some() {
        ask(
            store,
            "scope.name_ask",
            BrainAsk::ScopeName(brain.vault.get_untracked().unwrap_or_default()),
        );
    } else if closest(".brain-archive").is_some() {
        ask(
            store,
            "vault.archive_ask",
            BrainAsk::Archive(brain.vault.get_untracked().unwrap_or_default()),
        );
    } else if closest(".brain-unarchive").is_some() {
        let vault = brain.vault.get_untracked().unwrap_or_default();
        spawn_local(async move {
            match engine::call_with(
                "vault_unarchive",
                json!({"vault": vault}),
                json!({"actor": "owner"}),
            )
            .await
            {
                Ok(_) => store.toast(store.t("vault.unarchived")),
                Err(e) => store.toast(e.text(store)),
            }
            brain.redraw();
        });
    }
}

#[component]
pub fn Brain() -> impl IntoView {
    let store = use_store();
    let brain = use_brain();
    let snapshot = LocalResource::new(move || {
        let _ = (
            brain.rev.get(),
            brain.vault.get(),
            brain.scope.get(),
            brain.tab.get(),
        );
        read(store, brain)
    });
    let data = move || snapshot.get().unwrap_or_default();
    let vault_options = move || {
        let snap = data();
        if snap.vaults.is_empty() {
            return format!("<option>{}</option>", esc(&store.t("vault.none")));
        }
        let current = brain.vault.get().unwrap_or_default();
        snap.vaults
            .iter()
            .map(|v| {
                let name = text(&v["name"]);
                format!(
                    "<option value=\"{}\"{}>{} ({})</option>",
                    esc(&name),
                    if name == current { " selected" } else { "" },
                    esc(&name),
                    esc(&label(store, "vault.type", &text(&v["type"])))
                )
            })
            .collect::<String>()
    };
    let scope_names = move || {
        let snap = data();
        let current = brain.vault.get().unwrap_or_default();
        let Some(v) = snap.vaults.iter().find(|v| text(&v["name"]) == current) else {
            return Vec::new();
        };
        let mut names = vec![store.env.with_value(|e| e.default_scope.clone())];
        names.extend(
            v["scopes"]
                .as_array()
                .map(|a| a.iter().map(|s| text(&s["name"])).collect::<Vec<_>>())
                .unwrap_or_default(),
        );
        names
    };
    let scope_options = move || {
        let chosen = brain
            .scope
            .get()
            .unwrap_or_else(|| store.env.with_value(|e| e.default_scope.clone()));
        scope_names()
            .into_iter()
            .map(|n| {
                format!(
                    "<option value=\"{}\"{}>{}</option>",
                    esc(&n),
                    if n == chosen { " selected" } else { "" },
                    esc(&store.tp("brain.scope", &json!({"name": n})))
                )
            })
            .collect::<String>()
    };
    let inbox_count = move || {
        let n = data().inbox.len();
        if n == 0 {
            String::new()
        } else {
            format!("({n})")
        }
    };
    let tabs = TABS
        .into_iter()
        .map(|t| {
            let count = (t == "inbox").then(|| view! { " "<span class="brain-count">{inbox_count}</span> });
            view! { <a data-tab=t class:on=move || brain.tab.get() == t>{store.t(&format!("brain.tab.{t}"))}{count}</a> }
        })
        .collect_view();
    view! {
        <div id="brain-view" on:click=move |e| on_click(store, brain, &e)>
            <div class="vhead">
                <b>{store.t("nav.brain")}</b>
                <select class="brain-vault" title=store.t("brain.vault") inner_html=vault_options on:change=move |e| { brain.vault.set(Some(event_target_value(&e))); brain.scope.set(None); }></select>
                <select class="brain-scope" title=store.t("brain.scope_hint") hidden=move || scope_names().len() < 2 inner_html=scope_options on:change=move |e| brain.scope.set(Some(event_target_value(&e)))></select>
                <button class="brain-new" title=store.t("vault.new_ask")>"+ "{store.t("brain.vault")}</button>
                <span class="settings-tabs">{tabs}</span>
                <span class="sp"></span>
                <button data-x>{store.t("common.close")}</button>
            </div>
            <div class="vbody brain-body" inner_html=move || data().body></div>
        </div>
    }
}
