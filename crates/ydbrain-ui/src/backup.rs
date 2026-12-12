//! The backup tab of the settings view: the folder images are written into (the cloud drive folders found on this
//! computer are offered), how often and how many are kept, the last result, a backup on demand, and restoring an image
//! as new vaults.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value as Json, json};

use crate::engine;
use crate::store::{Store, use_store};

/// The interval set when a folder is chosen while automatic backups are off: once a day.
const DEFAULT_EVERY_HOURS: u32 = 24;
/// The intervals offered, in hours (0: only on demand), with their label keys.
const INTERVALS: [(u32, &str); 5] = [
    (0, "backup.every_never"),
    (1, "backup.every_hour"),
    (6, "backup.every_6_hours"),
    (24, "backup.every_day"),
    (168, "backup.every_week"),
];

fn text_at(value: &Json, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string()
}

fn number_at(value: &Json, pointer: &str) -> u64 {
    value.pointer(pointer).and_then(Json::as_u64).unwrap_or(0)
}

/// A recorded time `YYYY-MM-DDTHH:MM:SS` as `YYYY-MM-DD HH:MM`.
fn when(stamp: &str) -> String {
    stamp.replacen('T', " ", 1).chars().take(16).collect()
}

/// A size for people: kilobytes below one megabyte, else megabytes with one decimal.
fn size_text(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes < KB * KB {
        return format!("{} KB", bytes.div_ceil(KB));
    }
    #[expect(clippy::cast_precision_loss, reason = "a size shown to one decimal")]
    let mb = bytes as f64 / MB;
    format!("{mb:.1} MB")
}

/// The one-line summary of the last attempts.
fn status_line(store: Store, state: &Json) -> (String, bool) {
    if text_at(state, "/settings/folder").is_empty() {
        return (store.t("backup.status_off"), false);
    }
    let error = text_at(state, "/status/last_error");
    if !error.is_empty() {
        let cause = engine::EngineError {
            code: error,
            ..engine::EngineError::default()
        }
        .text(store);
        return (
            store.tp("backup.status_failed", &json!({"error": cause})),
            true,
        );
    }
    let last = text_at(state, "/status/last_success");
    if last.is_empty() {
        return (store.t("backup.status_never"), state["overdue"] == true);
    }
    let line = store.tp(
        "backup.status_last",
        &json!({"when": when(&last), "size": size_text(number_at(state, "/status/last_size"))}),
    );
    if state["overdue"] == true {
        return (format!("{line} {}", store.t("backup.status_overdue")), true);
    }
    (line, false)
}

#[component]
pub fn BackupSettings() -> impl IntoView {
    let store = use_store();
    let state = RwSignal::new(Json::Null);
    let folder = RwSignal::new(String::new());
    let every = RwSignal::new(0_u32);
    let keep = RwSignal::new(30_u32);
    let busy = RwSignal::new(false);
    let show = move |value: Json| {
        folder.set(text_at(&value, "/settings/folder"));
        every.set(u32::try_from(number_at(&value, "/settings/every_hours")).unwrap_or(0));
        keep.set(u32::try_from(number_at(&value, "/settings/keep")).unwrap_or(1));
        state.set(value);
    };
    let reload = move || {
        spawn_local(async move {
            match engine::call("backup_get", json!({})).await {
                Ok(value) => show(value),
                Err(e) => store.toast(e.text(store)),
            }
        });
    };
    reload();
    let points = RwSignal::new(Vec::<Json>::new());
    spawn_local(async move {
        if let Ok(Json::Array(found)) = engine::call("update_points", json!({})).await {
            points.set(found);
        }
    });
    // the restore program asks the owner, then closes this window and brings the version back
    let roll_back = move || {
        spawn_local(async move {
            if let Err(e) = engine::call("update_rollback", json!({})).await {
                store.toast(e.text(store));
            }
        });
    };
    // saves the settings shown, then writes an image at once when asked (a newly chosen folder gets one right away)
    let apply = move |then_backup: bool| {
        let args = json!({"folder": folder.get_untracked(), "every_hours": every.get_untracked(), "keep": keep.get_untracked()});
        spawn_local(async move {
            match engine::call("backup_set", args).await {
                Ok(value) => show(value),
                Err(e) => {
                    store.toast(e.text(store));
                    return;
                }
            }
            if !then_backup {
                store.toast(store.t("backup.saved"));
                return;
            }
            busy.set(true);
            match engine::call("backup_now", json!({})).await {
                Ok(_) => store.toast(store.t("backup.done")),
                Err(e) => {
                    store.toast(store.tp("backup.status_failed", &json!({"error": e.text(store)})));
                }
            }
            busy.set(false);
            reload();
        });
    };
    let choose = move |_| {
        spawn_local(async move {
            if let Ok(Json::String(path)) = engine::call("pick_folder", json!({})).await {
                folder.set(path);
                if every.get_untracked() == 0 {
                    every.set(DEFAULT_EVERY_HOURS);
                }
                apply(true);
            }
        });
    };
    let turn_off = move |_| {
        folder.set(String::new());
        apply(false);
    };
    let restore = move |path: String| {
        spawn_local(async move {
            match engine::call(
                "backup_restore",
                json!({"image": path, "lang": store.tr.with_value(|t| t.tag().to_string())}),
            )
            .await
            {
                Ok(value) => {
                    let names: Vec<String> = value["restored"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Json::as_str)
                        .map(str::to_string)
                        .collect();
                    store.toast(store.tp("backup.restored", &json!({"vaults": names.join(", ")})));
                    store.refresh_vaults();
                }
                Err(e) => store.toast(e.text(store)),
            }
        });
    };
    let intervals = move || {
        INTERVALS
            .iter()
            .map(|(hours, key)| {
                let selected = *hours == every.get();
                view! { <option value=hours.to_string() selected=selected>{store.t(key)}</option> }
            })
            .collect_view()
    };
    let image_rows = move || {
        let list = state.with(|s| s["images"].as_array().cloned().unwrap_or_default());
        if list.is_empty() {
            return view! { <div class="settings-item"><div class="settings-desc">{store.t("backup.no_images")}</div></div> }.into_any();
        }
        list.into_iter()
            .map(|image| {
                let path = text_at(&image, "/path");
                let name = text_at(&image, "/name");
                let size = size_text(number_at(&image, "/size"));
                view! {
                    <div class="settings-item backup-image">
                        <div class="settings-info"><div class="settings-name">{name}</div><div class="settings-desc">{size}</div></div>
                        <div class="settings-control"><button data-restore on:click=move |_| restore(path.clone())>{store.t("backup.restore")}</button></div>
                    </div>
                }
            })
            .collect_view()
            .into_any()
    };
    // the restore points earlier updates kept; the section shows only when there is one
    let point_rows = move || {
        let list = points.get();
        if list.is_empty() {
            return None;
        }
        let rows = list
            .into_iter()
            .map(|p| {
                let label = store.tp(
                    "update.point",
                    &json!({"version": text_at(&p, "/version"), "when": when(&text_at(&p, "/created"))}),
                );
                view! {
                    <div class="settings-item update-point">
                        <div class="settings-info"><div class="settings-name">{label}</div></div>
                        <div class="settings-control"><button data-rollback on:click=move |_| roll_back()>{store.t("update.restore")}</button></div>
                    </div>
                }
            })
            .collect_view();
        Some(view! {
            <div class="settings-item settings-heading"><div class="settings-name">{store.t("update.title")}</div></div>
            <div class="settings-item"><div class="settings-info"><div class="settings-desc">{store.t("update.intro")}</div></div></div>
            {rows}
        })
    };
    view! {
        <div class="settings-group backup-settings">
            <div class="settings-item settings-heading"><div class="settings-name">{store.t("backup.title")}</div></div>
            <div class="settings-item"><div class="settings-info"><div class="settings-desc">{store.t("backup.intro")}</div></div></div>
            <div class="settings-item">
                <div class="settings-info"><div class="settings-name">{store.t("backup.folder")}</div><div class="settings-desc">{store.t("backup.folder_hint")}</div></div>
                <div class="settings-control">
                    <span class="backup-folder">{move || folder.get()}</span>
                    <button data-backup-choose on:click=choose>{store.t("backup.choose")}</button>
                    <button data-backup-off style:display=move || if folder.with(String::is_empty) { "none" } else { "" } on:click=turn_off>{store.t("backup.turn_off")}</button>
                </div>
            </div>
            <div class="settings-item">
                <div class="settings-info"><div class="settings-name">{store.t("backup.every")}</div></div>
                <div class="settings-control"><select class="backup-every" on:change=move |e| { every.set(event_target_value(&e).parse().unwrap_or(0)); apply(false); }>{intervals}</select></div>
            </div>
            <div class="settings-item">
                <div class="settings-info"><div class="settings-name">{store.t("backup.keep")}</div></div>
                <div class="settings-control"><input class="backup-keep" type="number" min="1" prop:value=move || keep.get().to_string() on:change=move |e| { keep.set(event_target_value(&e).parse().unwrap_or(1)); apply(false); }/></div>
            </div>
            <div class="settings-item">
                <div class="settings-info">
                    <div class="settings-desc backup-status" class:settings-error=move || state.with(|s| status_line(store, s).1)>{move || state.with(|s| status_line(store, s).0)}</div>
                    <div class="settings-desc">{store.t("backup.upload_note")}</div>
                </div>
                <div class="settings-control">
                    <button data-backup-now disabled=move || busy.get() || folder.with(String::is_empty) on:click=move |_| apply(true)>{move || if busy.get() { store.t("backup.running") } else { store.t("backup.now") }}</button>
                </div>
            </div>
            <div class="settings-item settings-heading"><div class="settings-name">{store.t("backup.images")}</div></div>
            {image_rows}
            {point_rows}
        </div>
    }
}
