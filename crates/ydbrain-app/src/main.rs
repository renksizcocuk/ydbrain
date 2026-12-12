//! YDBrain desktop app: the Rust window (crates/ydbrain-ui, WebAssembly) in a WebView2 shell. The window reaches the engine only
//! through the `ydbrain` protocol: `POST /call` runs one verb of the engine's verb table, `GET /file?path=` serves a
//! file of the vaults (images in notes). Everything stays in the install folder, the web view's own data included.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};

use serde_json::{Value as Json, json};
use tauri::http::{Request, Response, StatusCode};
use tauri::{WebviewUrl, WebviewWindowBuilder};
use ydbrain_core::verbs::{self, Install};

use crate::watch::Changes;

mod place;
mod watch;

/// The command-line program agents connect to (its name differs from the app's in more than letter case).
const AGENT_PROGRAM: &str = "ydbrain-cli.exe";
/// Name of the engine protocol.
const PROTOCOL: &str = "ydbrain";
/// The window's page inside the bundled assets.
const PAGE: &str = "index.html";
/// Window size and smallest size.
const SIZE: (f64, f64) = (1360.0, 860.0);
const MIN_SIZE: (f64, f64) = (760.0, 480.0);
/// Window position used by screenshot tests: far off every screen.
const OFFSCREEN: f64 = -32000.0;
/// Environment variables the tests set.
const HIDDEN_ENV: &str = "YDBRAIN_HIDDEN";
const CDP_ENV: &str = "YDBRAIN_CDP";
/// The only origin allowed to read the engine's replies: the window itself.
const WINDOW_ORIGIN: &str = "http://tauri.localhost";
const LANG_ENV: &str = "YDBRAIN_LANG";
/// The web view's default browser arguments (kept when a debugging port is added for tests).
const DEFAULT_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";
/// How often the window checks whether an automatic backup image is due, and how long it waits after starting.
const BACKUP_CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);
const BACKUP_FIRST_CHECK: std::time::Duration = std::time::Duration::from_secs(60);
/// The installer's copy kept with the restore points, which brings the previous version back.
const RESTORE_PROGRAM: &str = "YDBrain-restore.exe";
/// Bundled language packs when running from the build folder.
const SOURCE_LOCALES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/locales");

fn install() -> Install {
    let place = ydbrain_host::place();
    let root = ydbrain_host::root();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| root.clone());
    let shipped = exe_dir.join("locales");
    Install {
        locales: if shipped.is_dir() {
            shipped
        } else {
            PathBuf::from(SOURCE_LOCALES)
        },
        agent_program: exe_dir.join(AGENT_PROGRAM),
        lang: std::env::var(LANG_ENV).ok().filter(|l| !l.is_empty()),
        version: ydbrain_core::VERSION.to_string(),
        vaults: place.vaults,
        data: place.data,
        root,
    }
}

fn respond(status: StatusCode, content_type: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("Content-Type", content_type)
        .header("Access-Control-Allow-Origin", WINDOW_ORIGIN)
        .body(body)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

fn json_response(value: &Json) -> Response<Vec<u8>> {
    respond(
        StatusCode::OK,
        "application/json",
        value.to_string().into_bytes(),
    )
}

/// Runs one verb from a `/call` request body (`{verb, args, ctx}`).
fn call(install: &Install, changes: &Changes, body: &[u8]) -> Json {
    let request: Json = serde_json::from_slice(body).unwrap_or(Json::Null);
    let verb = request["verb"].as_str().unwrap_or_default();
    let args = request.get("args").cloned().unwrap_or_else(|| json!({}));
    let ctx = request
        .get("ctx")
        .cloned()
        .filter(|c| !c.is_null())
        .unwrap_or_else(|| json!({}));
    if verb == "changes" {
        return json!({"ok": changes.reply()});
    }
    if verb == "open_folder" {
        // only the vaults folder: the window cannot make Explorer open anything else (a link, a program)
        let opened = std::process::Command::new("explorer")
            .arg(&install.vaults)
            .spawn();
        return match opened {
            Ok(_) => json!({"ok": null}),
            Err(e) => json!({"error": {"code": "io", "message": e.to_string()}}),
        };
    }
    if verb == "pick_folder" {
        // the native Windows folder dialog; the path comes back to the window, which saves it as the backup folder
        let title = early_translator(install).t("backup.pick_title", &Json::Null);
        let picked = rfd::FileDialog::new().set_title(title).pick_folder();
        return json!({"ok": picked.map(|p| p.to_string_lossy().into_owned())});
    }
    if verb == "update_rollback" {
        // the restore program asks, needs the program files free and restarts YDBrain itself: the window closes
        if start_restore(install) {
            std::process::exit(0);
        }
        return json!({"error": {"code": "not_found", "message": RESTORE_PROGRAM}});
    }
    if verb == "desktop_shortcut" {
        return match desktop_shortcut() {
            Ok(()) => json!({"ok": null}),
            Err(message) => json!({"error": {"code": "io", "message": message}}),
        };
    }
    match verbs::call(install, verb, &args, &ctx, ydbrain_host::now()) {
        Ok(value) => json!({"ok": value}),
        Err(e) => json!({"error": verbs::error_json(&e)}),
    }
}

/// Percent-decoding of a query value (`+` is a space).
fn query_value(query: &str, key: &str) -> Option<String> {
    let raw = query
        .split('&')
        .find_map(|pair| pair.strip_prefix(&format!("{key}=")))?;
    let bytes = raw.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() + 1 {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().map(str::to_lowercase).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("bmp") => "image/bmp",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// Serves a file of the vaults (`/file?path=`); anything outside the vaults root is refused.
fn file(install: &Install, query: &str) -> Response<Vec<u8>> {
    let Some(wanted) = query_value(query, "path") else {
        return respond(StatusCode::BAD_REQUEST, "text/plain", b"no path".to_vec());
    };
    let Ok(target) = ydbrain_core::files::in_root(&install.vaults, &wanted) else {
        return respond(
            StatusCode::FORBIDDEN,
            "text/plain",
            b"outside the vaults folder".to_vec(),
        );
    };
    match std::fs::read(&target) {
        Ok(bytes) => respond(StatusCode::OK, mime(&target), bytes),
        Err(_) => respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec()),
    }
}

fn handle(install: &Install, changes: &Changes, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    match request.uri().path() {
        "/call" => json_response(&call(install, changes, request.body())),
        "/file" => file(install, request.uri().query().unwrap_or_default()),
        _ => respond(
            StatusCode::NOT_FOUND,
            "text/plain",
            b"unknown address".to_vec(),
        ),
    }
}

/// A translator for messages shown before the window exists: the bundled packs, in the language of Windows.
fn early_translator(install: &Install) -> ydbrain_i18n::Translator {
    let bundled = std::fs::read_dir(&install.locales)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let tag = path.file_stem()?.to_string_lossy().into_owned();
            let pack = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
            Some((tag, pack))
        })
        .collect();
    let packs = ydbrain_i18n::Packs {
        bundled,
        user: std::collections::BTreeMap::new(),
    };
    let wanted = ydbrain_host::shell::ui_language()
        .unwrap_or_else(|| ydbrain_i18n::SOURCE_LANGUAGE.to_string());
    ydbrain_i18n::Translator::new(&packs, &packs.pick(&wanted))
}

/// Makes sure the Windows components the programs need are there: when one is missing, asks, then downloads it from
/// Microsoft and installs it. Returns whether the window can open.
fn ensure_components(install: &Install) -> bool {
    use ydbrain_host::components;
    use ydbrain_host::shell::{self, Answer, MessageKind};
    let missing = components::missing();
    if missing.is_empty() {
        return true;
    }
    let t = early_translator(install);
    let names: Vec<&str> = missing.iter().map(|c| c.name).collect();
    let ask = t.t("components.ask", &json!({"names": names.join(", ")}));
    if shell::message("YDBrain", &ask, MessageKind::Question) != Answer::Yes {
        return components::WEBVIEW2.installed();
    }
    let work = components::work_dir();
    for component in missing {
        if let Err(error) = component.install(&work) {
            let text = t.t(
                "components.failed",
                &json!({"name": component.name, "error": error}),
            );
            let _ = shell::message("YDBrain", &text, MessageKind::Error);
        }
    }
    let _ = std::fs::remove_dir(&work);
    // the window itself needs only WebView2
    components::WEBVIEW2.installed()
}

fn main() {
    // the remote-debugging port is for the window test only: release builds never open it
    let debug_port = std::env::var(CDP_ENV)
        .ok()
        .filter(|p| cfg!(debug_assertions) && !p.is_empty());
    let install = install();
    if !ensure_components(&install) {
        return;
    }
    // tests and development builds run from scratch folders: only a real install settles its place
    let real_install =
        !cfg!(debug_assertions) && std::env::var_os(ydbrain_host::ROOT_ENV).is_none();
    if real_install && place::settle(&install, &early_translator(&install)) == place::Next::Quit {
        return;
    }
    if real_install && !offer_interrupted_update(&install) {
        return;
    }
    let web_data = install.data.join("webview");
    let hidden = std::env::var(HIDDEN_ENV).unwrap_or_default();
    let changes = Changes::watch(&install.vaults);
    start_backup_timer(install.clone());
    let protocol_install = install;
    let result = tauri::Builder::default()
        .register_uri_scheme_protocol(PROTOCOL, move |_ctx, request| {
            handle(&protocol_install, &changes, &request)
        })
        .setup(move |app| {
            let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App(PAGE.into()))
                .title("YDBrain")
                .inner_size(SIZE.0, SIZE.1)
                .min_inner_size(MIN_SIZE.0, MIN_SIZE.1)
                .data_directory(web_data.clone())
                .visible(hidden.is_empty());
            if let Some(port) = &debug_port {
                window = window.additional_browser_args(&format!(
                    "{DEFAULT_BROWSER_ARGS} --remote-debugging-port={port}"
                ));
            }
            if hidden == "offscreen" {
                window = window
                    .position(OFFSCREEN, OFFSCREEN)
                    .focused(false)
                    .visible(true);
            }
            window.build()?;
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("YDBrain could not start: {e}");
        std::process::exit(1);
    }
}

/// Starts the restore program kept with the restore points; reports whether it started.
fn start_restore(install: &Install) -> bool {
    let program = install
        .root
        .join(ydbrain_core::update::ROLLBACK_DIR)
        .join(RESTORE_PROGRAM);
    program.is_file()
        && std::process::Command::new(&program)
            .arg("rollback")
            .spawn()
            .is_ok()
}

/// After an update that stopped half way, offers the version from before it. Returns whether the window opens.
fn offer_interrupted_update(install: &Install) -> bool {
    use ydbrain_host::shell::{self, Answer, MessageKind};
    if !ydbrain_core::update::interrupted(&install.data) {
        return true;
    }
    let ask = early_translator(install).t("update.interrupted", &Json::Null);
    !(shell::message("YDBrain", &ask, MessageKind::Question) == Answer::Yes
        && start_restore(install))
}

/// Writes an automatic backup image whenever one is due while the window is open. The result, failures included, is
/// recorded by the engine in the backup status the settings view shows.
fn start_backup_timer(install: Install) {
    std::thread::spawn(move || {
        std::thread::sleep(BACKUP_FIRST_CHECK);
        loop {
            let _ = verbs::call(
                &install,
                "backup_if_due",
                &json!({}),
                &json!({}),
                ydbrain_host::now(),
            );
            std::thread::sleep(BACKUP_CHECK_EVERY);
        }
    });
}

/// Puts a YDBrain shortcut with the program icon on the desktop.
fn desktop_shortcut() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    ydbrain_host::shell::create_shortcut(ydbrain_host::shell::Folder::Desktop, "YDBrain", &exe, "")
}
