use serde::{Deserialize, Serialize};
use tauri::Manager;
use tauri_plugin_store::StoreExt;

const API_KEYS_STORE: &str = "api_keys.json";

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct SessionDto {
    pub id: String,
    pub title: String,
    #[serde(rename = "startedAt")]
    pub started_at: String,
    #[serde(rename = "endedAt")]
    pub ended_at: Option<String>,
    #[serde(rename = "durationSec")]
    pub duration_sec: u64,
    #[serde(rename = "counterpartLabel")]
    pub counterpart_label: Option<String>,
    pub status: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct StartSessionParams {
    pub title: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ApiKeyStatus {
    pub set: bool,
    pub hint: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AllApiKeyStatus {
    pub deepgram: ApiKeyStatus,
    pub anthropic: ApiKeyStatus,
    pub openai: ApiKeyStatus,
    pub google: ApiKeyStatus,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ShareResult {
    pub url: String,
}

const VALID_PROVIDERS: [&str; 4] = ["deepgram", "anthropic", "openai", "google"];

fn key_status_from_store(store: &tauri_plugin_store::Store<tauri::Wry>, provider: &str) -> ApiKeyStatus {
    let store_key = format!("api_key_{provider}");
    match store.get(&store_key) {
        Some(serde_json::Value::String(key)) if !key.is_empty() => {
            let len = key.len();
            let hint = if len >= 8 {
                format!("{}...{}", &key[..4], &key[len - 4..])
            } else {
                "****".to_string()
            };
            ApiKeyStatus { set: true, hint: Some(hint) }
        }
        _ => ApiKeyStatus { set: false, hint: None },
    }
}

#[tauri::command]
pub async fn save_api_key(app: tauri::AppHandle, provider: String, key: String) -> Result<(), String> {
    if !VALID_PROVIDERS.contains(&provider.as_str()) {
        return Err(format!("unknown provider: {provider}"));
    }
    let store = app.store(API_KEYS_STORE).map_err(|e| format!("store error: {e}"))?;
    let store_key = format!("api_key_{provider}");
    if key.trim().is_empty() {
        store.delete(&store_key);
    } else {
        store.set(&store_key, serde_json::Value::String(key.trim().to_string()));
    }
    store.save().map_err(|e| format!("save error: {e}"))?;
    Ok(())
}

#[tauri::command]
pub async fn get_api_key_status(app: tauri::AppHandle) -> Result<AllApiKeyStatus, String> {
    let store = app.store(API_KEYS_STORE).map_err(|e| format!("store error: {e}"))?;
    Ok(AllApiKeyStatus {
        deepgram: key_status_from_store(&store, "deepgram"),
        anthropic: key_status_from_store(&store, "anthropic"),
        openai: key_status_from_store(&store, "openai"),
        google: key_status_from_store(&store, "google"),
    })
}

#[tauri::command]
pub async fn start_session(_params: StartSessionParams) -> Result<SessionDto, String> {
    todo!()
}

#[tauri::command]
pub async fn stop_session(_id: String) -> Result<SessionDto, String> {
    todo!()
}

#[tauri::command]
pub async fn get_session(_id: String) -> Result<SessionDto, String> {
    todo!()
}

#[tauri::command]
pub async fn list_sessions() -> Result<Vec<SessionDto>, String> {
    Ok(vec![])
}

#[tauri::command]
pub async fn export_session(_id: String, _format: String) -> Result<String, String> {
    todo!()
}

#[tauri::command]
pub async fn share_session(_id: String, _audience: String) -> Result<ShareResult, String> {
    todo!()
}

#[tauri::command]
pub async fn get_audit(_id: String) -> Result<serde_json::Value, String> {
    todo!()
}

#[tauri::command]
pub async fn get_settings() -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({}))
}

#[tauri::command]
pub async fn update_settings(_patch: serde_json::Value) -> Result<(), String> {
    Ok(())
}
