//! Vault schema: the single source for record types, folders, id prefixes, status machines and required fields.

/// Version of the vault layout written into `.ydbrain/vault.yaml` and every record.
pub const SCHEMA_VERSION: u32 = 1;
/// Folder inside a vault that marks it as a vault.
pub const MARKER_DIR: &str = ".ydbrain";
/// Settings file inside the marker folder.
pub const VAULT_FILE: &str = "vault.yaml";
/// Folder of the daily log files.
pub const LOGS_FOLDER: &str = "logs";
/// Scope used when a vault has no sub-projects or a record names none.
pub const DEFAULT_SCOPE: &str = "general";
/// File-name fragment for a record whose title has no usable characters.
pub const UNTITLED_SLUG: &str = "record";
/// Longest title fragment in a record's file name, in UTF-16 code units.
pub const MAX_SLUG_UNITS: usize = 60;
/// Every folder of a new vault.
pub const FOLDERS: [&str; 7] = [
    "decisions",
    "facts",
    "lessons",
    "handoffs",
    "logs",
    "notes",
    "tasks",
];
/// Folder of the task boards.
pub const BOARD_FOLDER: &str = "tasks";
/// File name of a task board.
pub const BOARD_FILE: &str = "tasks.md";
/// Section a new task goes to when no group is given.
pub const DEFAULT_GROUP: &str = "Next";
/// Vault types: a project has a goal and an end; an ongoing vault holds lasting work; a shared vault holds knowledge
/// the other vaults read; an archived vault is finished and read-only.
pub const VAULT_TYPES: [&str; 4] = ["project", "ongoing", "shared", "archived"];
/// Type of a new vault when none is given.
pub const DEFAULT_VAULT_TYPE: &str = "project";
/// Type name of an archived vault.
pub const ARCHIVED: &str = "archived";
/// Type name of a project vault (the only type with a goal and an end condition).
pub const PROJECT: &str = "project";
/// Type name of a shared vault.
pub const SHARED: &str = "shared";
/// Name of the shared vault created for cross-project memory.
pub const SHARED_VAULT: &str = "Shared";

/// One record type: its id prefix, folder, status machine and fields.
#[derive(Debug, PartialEq, Eq)]
pub struct RecordType {
    /// Type name written into the record (`decision`, `fact`, `lesson`, `handoff`).
    pub name: &'static str,
    /// Id prefix (`D` for `D-0001`).
    pub prefix: char,
    /// Folder inside the vault.
    pub folder: &'static str,
    /// Status of a new record.
    pub initial: &'static str,
    /// Allowed next statuses per status; a status with no entry is final.
    pub transitions: &'static [(&'static str, &'static [&'static str])],
    /// Fields a new record must have.
    pub required: &'static [&'static str],
    /// Optional fields of this type (besides title, status, subject, key and value).
    pub fields: &'static [&'static str],
    /// Status at which the body is frozen (its hash is stored in `body_sha`).
    pub frozen_when: Option<&'static str>,
}

impl RecordType {
    /// Statuses reachable in one step from `status`.
    pub fn next_statuses(&self, status: &str) -> &'static [&'static str] {
        self.transitions
            .iter()
            .find(|(from, _)| *from == status)
            .map_or(&[], |(_, to)| to)
    }

    /// Whether `status` can be reached from the initial status.
    pub fn reachable(&self, status: &str) -> bool {
        let mut seen = vec![self.initial];
        let mut queue = vec![self.initial];
        while let Some(current) = queue.pop() {
            for next in self.next_statuses(current) {
                if !seen.contains(next) {
                    seen.push(next);
                    queue.push(next);
                }
            }
        }
        seen.contains(&status)
    }
}

/// Decisions: what we do. Accepted decisions are frozen and replaced only by a decision that supersedes them.
pub const DECISION: RecordType = RecordType {
    name: "decision",
    prefix: 'D',
    folder: "decisions",
    initial: "proposed",
    transitions: &[
        ("proposed", &["accepted", "rejected"]),
        ("accepted", &["superseded", "deprecated"]),
    ],
    required: &["title", "subject"],
    fields: &[
        "verdict",
        "confirmed",
        "decided_by",
        "source_quote",
        "supersedes",
        "superseded_by",
        "review_after",
        "body_sha",
        "pinned",
        "scope",
        "class",
        "exception_of",
        "review",
        "reviewed_by",
        "reviewed_on",
        "review_note",
    ],
    frozen_when: Some("accepted"),
};

/// Facts: what is true now; a new value for a key closes the old one.
pub const FACT: RecordType = RecordType {
    name: "fact",
    prefix: 'F',
    folder: "facts",
    initial: "active",
    transitions: &[("active", &["invalidated"])],
    required: &["title", "key", "value"],
    fields: &[
        "valid_from",
        "valid_to",
        "verified_at",
        "invalidated_by",
        "kind",
        "scope",
        "review",
        "reviewed_by",
        "reviewed_on",
        "review_note",
    ],
    frozen_when: None,
};

/// Lessons: one thing learned each, with sources and typed links.
pub const LESSON: RecordType = RecordType {
    name: "lesson",
    prefix: 'L',
    folder: "lessons",
    initial: "active",
    transitions: &[("active", &["superseded", "retracted"])],
    required: &["title"],
    fields: &[
        "subjects",
        "links",
        "sources",
        "last_confirmed",
        "confirmations",
        "occasion",
        "retract_reason",
        "superseded_by",
        "review",
        "reviewed_by",
        "reviewed_on",
        "review_note",
    ],
    frozen_when: None,
};

/// Handoffs: where the work stands; the newest per scope is current.
pub const HANDOFF: RecordType = RecordType {
    name: "handoff",
    prefix: 'H',
    folder: "handoffs",
    initial: "current",
    transitions: &[("current", &["replaced"])],
    required: &["title"],
    fields: &["done", "running", "next", "resume", "replaced_by", "scope"],
    frozen_when: None,
};

/// All record types in their canonical order.
pub const RECORD_TYPES: [&RecordType; 4] = [&DECISION, &FACT, &LESSON, &HANDOFF];

/// A record type by name.
pub fn record_type(name: &str) -> Option<&'static RecordType> {
    RECORD_TYPES.iter().copied().find(|t| t.name == name)
}

/// A record type by id prefix.
pub fn record_type_by_prefix(prefix: char) -> Option<&'static RecordType> {
    RECORD_TYPES.iter().copied().find(|t| t.prefix == prefix)
}

/// Verdicts a decision can give about its subject; they drive the index and the "do not redo" list.
pub const VERDICTS: [&str; 4] = ["approved", "rejected", "retired", "chosen"];
/// Verdicts that say a subject must not be redone.
pub const NEGATIVE_VERDICTS: [&str; 2] = ["rejected", "retired"];
/// Days after which a fact needs re-verification, by kind.
pub const FACT_TTL_DAYS: [(&str, f64); 4] = [
    ("path", 90.0),
    ("setting", 60.0),
    ("command", 60.0),
    ("measurement", 30.0),
];
/// Re-verification age of a fact of any other kind.
pub const FACT_TTL_DEFAULT_DAYS: f64 = 90.0;
/// A task in progress whose board has not changed for this many days is reported as stalled.
pub const STALE_TASK_DAYS: f64 = 14.0;
/// Character budget of the opening context (about 1,500 tokens).
pub const STATUS_BUDGET_CHARS: usize = 6000;
/// Actor name of the human owner; every other actor is an agent.
pub const OWNER: &str = "owner";
/// Generated status file of a vault.
pub const STATUS_FILE: &str = "STATUS.md";
/// Generated index file of a vault.
pub const INDEX_FILE: &str = "INDEX.md";
/// New lessons an agent may write in one session.
pub const NEW_LESSONS_PER_SESSION: f64 = 5.0;
/// New lessons an agent may write in one handoff.
pub const NEW_LESSONS_PER_HANDOFF: usize = 3;
/// Folder of free notes.
pub const NOTES_FOLDER: &str = "notes";
/// File of subject aliases.
pub const ALIASES_FILE_NAME: &str = crate::subjects::ALIASES_FILE;
