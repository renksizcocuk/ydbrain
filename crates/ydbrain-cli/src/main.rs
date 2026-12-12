//! `ydbrain-cli`: the console door to the YDBrain engine. `ydbrain-cli mcp` serves agents over stdio; `ydbrain-cli session-start`
//! is the agents' session-start hook, `ydbrain-cli pre-compact` their pre-compaction hook; `ydbrain-cli version` prints
//! the version; `ydbrain-cli backup [--if-due]` writes a backup image into the folder chosen in the window (for
//! agents and the Windows Task Scheduler); `ydbrain-cli update verify` checks the vaults after an update (the
//! installer runs it) and `ydbrain-cli update status` reports the update journal and the restore points.

mod pre_compact;
mod server;
mod session_start;
mod tools;

use std::io::Write;
use std::process::ExitCode;

/// Usage text.
const USAGE: &str = "usage: ydbrain-cli <mcp | session-start | pre-compact | backup [--if-due] | update <verify | status> | version>";
/// The flag that makes `backup` write an image only when one is due.
const IF_DUE: &str = "--if-due";

/// When `backup` writes an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    /// Every time it runs.
    Always,
    /// Only when the interval chosen in the window has passed since the last success.
    IfDue,
}

/// Writes a backup image (only when due with `--if-due`) and prints where it went; a failure prints its cause and
/// exits non-zero, so a scheduled backup never fails silently.
fn backup(when: When) -> ExitCode {
    use ydbrain_core::backup;
    let place = ydbrain_host::place();
    let now = ydbrain_host::now().now;
    if when == When::IfDue
        && !backup::due(
            &backup::settings(&place.data),
            &backup::status(&place.data),
            now,
        )
    {
        println!("backup: not due");
        return ExitCode::SUCCESS;
    }
    match backup::create_image(
        &place.vaults,
        &place.data,
        now,
        &backup::this_host(),
        ydbrain_core::VERSION,
    ) {
        Ok(image) => {
            println!("backup: {} ({} bytes)", image.path, image.size);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("backup failed: {}: {}", e.code, e.message);
            ExitCode::FAILURE
        }
    }
}

/// `update verify`: the vaults against the newest restore point (exit 1 when a file is missing or changed);
/// `update status`: the journal and the restore points as JSON.
fn update(action: &str) -> ExitCode {
    use ydbrain_core::update;
    let root = ydbrain_host::root();
    match action {
        "verify" => match update::verify(&root) {
            Ok(problems) if problems.is_empty() => {
                println!("update check: ok");
                ExitCode::SUCCESS
            }
            Ok(problems) => {
                println!("update check: changed or missing: {}", problems.join(", "));
                ExitCode::FAILURE
            }
            Err(e) => {
                println!("update check failed: {}: {}", e.code, e.message);
                ExitCode::FAILURE
            }
        },
        "status" => {
            let points: Vec<serde_json::Value> = update::points(&root)
                .into_iter()
                .map(|p| serde_json::json!({"version": p.version, "created": p.created}))
                .collect();
            let journal = update::journal(&root.join("data"));
            println!(
                "{}",
                serde_json::json!({"journal": journal, "restore_points": points})
            );
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_default();
    let mut stdout = std::io::stdout();
    let written = match command.as_str() {
        "mcp" => server::serve(ydbrain_host::place()),
        "session-start" => writeln!(stdout, "{}", session_start::output(&ydbrain_host::place())),
        "pre-compact" => writeln!(stdout, "{}", pre_compact::output(&ydbrain_host::place())),
        "backup" => {
            let when = if std::env::args().nth(2).as_deref() == Some(IF_DUE) {
                When::IfDue
            } else {
                When::Always
            };
            return backup(when);
        }
        "update" => return update(&std::env::args().nth(2).unwrap_or_default()),
        "version" | "--version" => writeln!(stdout, "ydbrain-cli {}", ydbrain_core::VERSION),
        _ => {
            let _ = writeln!(std::io::stderr(), "{USAGE}");
            return ExitCode::from(2);
        }
    };
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "ydbrain-cli: {e}");
            ExitCode::FAILURE
        }
    }
}
