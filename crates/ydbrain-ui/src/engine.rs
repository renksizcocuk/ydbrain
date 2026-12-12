//! The window's only door to the engine: one request to the shell's `ydbrain` protocol per verb (`POST /call` with
//! `{verb, args, ctx}`), answered with `{ok}` or `{error}`.

use serde_json::{Value as Json, json};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Request, RequestInit, Response};

/// Where the shell answers engine verbs.
const CALL_URL: &str = "http://ydbrain.localhost/call";

/// An engine error as the views show it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EngineError {
    /// Machine code (a language pack key for translated messages).
    pub code: String,
    /// Plain message.
    pub message: String,
    /// What to do about it, when the engine says.
    pub hint: String,
    /// A fresh session token, when the error carries one.
    pub token: Option<String>,
    /// Values for the placeholders of the error's language pack text.
    pub params: Box<Json>,
}

impl EngineError {
    /// The error in the interface language: the engine's own language pack key with its values, else the text of
    /// `error.<code>`, else a general sentence naming the code. The engine's English message is never shown.
    pub fn text(&self, store: crate::store::Store) -> String {
        let params = if self.params.is_object() {
            (*self.params).clone()
        } else {
            json!({})
        };
        let own = store.tp(&self.code, &params);
        if own != self.code {
            return own;
        }
        let key = format!("error.{}", self.code);
        let known = store.tp(&key, &params);
        if known == key {
            store.tp("error.unknown", &json!({"code": self.code}))
        } else {
            known
        }
    }
}

fn transport(e: &JsValue) -> EngineError {
    EngineError {
        code: "transport".into(),
        message: format!("{e:?}"),
        ..EngineError::default()
    }
}

/// Runs one engine verb as the owner.
pub async fn call(verb: &str, args: Json) -> Result<Json, EngineError> {
    call_with(verb, args, Json::Null).await
}

/// Runs one engine verb with a context (actor and session token for writes to a vault).
pub async fn call_with(verb: &str, args: Json, ctx: Json) -> Result<Json, EngineError> {
    let init = RequestInit::new();
    init.set_method("POST");
    // a simple request (text/plain): no preflight
    init.set_body(&JsValue::from_str(
        &json!({"verb": verb, "args": args, "ctx": ctx}).to_string(),
    ));
    let request = Request::new_with_str_and_init(CALL_URL, &init).map_err(|e| transport(&e))?;
    request
        .headers()
        .set("Content-Type", "text/plain")
        .map_err(|e| transport(&e))?;
    let window = web_sys::window().ok_or_else(|| transport(&JsValue::from_str("no window")))?;
    let response: Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| transport(&e))?
        .dyn_into()
        .map_err(|e| transport(&e))?;
    let text = JsFuture::from(response.text().map_err(|e| transport(&e))?)
        .await
        .map_err(|e| transport(&e))?;
    let body: Json = serde_json::from_str(&text.as_string().unwrap_or_default())
        .map_err(|e| transport(&JsValue::from_str(&e.to_string())))?;
    match body.get("error") {
        Some(e) if !e.is_null() => Err(EngineError {
            code: e["code"].as_str().unwrap_or_default().to_string(),
            message: e["message"].as_str().unwrap_or_default().to_string(),
            hint: e["hint"].as_str().unwrap_or_default().to_string(),
            token: e["token"].as_str().map(str::to_string),
            params: Box::new(e.get("params").cloned().unwrap_or(Json::Null)),
        }),
        _ => Ok(body.get("ok").cloned().unwrap_or(Json::Null)),
    }
}

/// Runs one engine verb and reads its reply as `T`.
pub async fn call_as<T: serde::de::DeserializeOwned>(
    verb: &str,
    args: Json,
) -> Result<T, EngineError> {
    let reply = call(verb, args).await?;
    serde_json::from_value(reply).map_err(|e| EngineError {
        code: "reply".into(),
        message: format!("{verb}: {e}"),
        ..EngineError::default()
    })
}
