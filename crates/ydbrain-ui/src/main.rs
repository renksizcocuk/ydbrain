//! YDBrain window, written in Rust and compiled to WebAssembly. It reads the engine's environment and language
//! packs, picks the interface language (the engine's forced language, else the saved choice, else the system
//! language, else English) and mounts the views.

mod app;
mod backup;
mod board;
mod brain;
mod commands;
mod engine;
mod files;
mod graph;
mod icons;
mod modal;
mod settings;
mod storage;
mod store;

use leptos::prelude::*;
use serde_json::json;
use ydbrain_i18n::{Packs, Translator};
use ydbrain_ui_model::types::Env;

async fn start() {
    let env = engine::call_as::<Env>("env", json!({}))
        .await
        .unwrap_or_default();
    let packs = engine::call("i18n_packs", json!({}))
        .await
        .map(|p| Packs::from_plain(&p))
        .unwrap_or_default();
    let system = web_sys::window()
        .and_then(|w| w.navigator().language())
        .unwrap_or_default();
    let wanted = env
        .lang
        .clone()
        .filter(|l| !l.is_empty())
        .or_else(|| storage::text(storage::LANGUAGE))
        .or_else(|| env.install_lang.clone())
        .unwrap_or(system);
    let tag = packs.pick(&wanted);
    if let Some(root) = document().document_element() {
        let _ = root.set_attribute("lang", &tag);
    }
    let store = store::Store::new(env, Translator::new(&packs, &tag), packs.languages());
    leptos::mount::mount_to_body(move || view! { <app::App store=store/> });
}

/// Sends panics to the console, so a failure in the window is readable instead of a bare `unreachable`.
fn report_panics() {
    std::panic::set_hook(Box::new(|info| {
        web_sys::console::error_1(&info.to_string().into())
    }));
}

fn main() {
    report_panics();
    // the first task starts before the views mount, so before Leptos has set up its executor
    wasm_bindgen_futures::spawn_local(start());
}
