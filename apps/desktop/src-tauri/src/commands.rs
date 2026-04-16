use keyring::Entry;
use serde::{Deserialize, Serialize};

const KEYRING_SERVICE: &str = "com.discovery.app";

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

fn get_key_entry(provider: &str) -> Result<Entry, String> {
    Entry::new(KEYRING_SERVICE, &format!("api_key_{provider}"))
        .map_err(|e| format!("keyring error: {e}"))
}

fn key_status(provider: &str) -> ApiKeyStatus {
    let entry = match get_key_entry(provider) {
        Ok(e) => e,
        Err(_) => return ApiKeyStatus { set: false, hint: None },
    };
    match entry.get_password() {
        Ok(key) if !key.is_empty() => {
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
pub async fn save_api_key(provider: String, key: String) -> Result<(), String> {
    let valid_providers = ["deepgram", "anthropic", "openai", "google"];
    if !valid_providers.contains(&provider.as_str()) {
        return Err(format!("unknown provider: {provider}"));
    }
    if key.trim().is_empty() {
        let entry = get_key_entry(&provider)?;
        entry.delete_credential().map_err(|e| format!("delete failed: {e}"))?;
        return Ok(());
    }
    let entry = get_key_entry(&provider)?;
    entry.set_password(key.trim()).map_err(|e| format!("save failed: {e}"))?;
    Ok(())
}

#[tauri::command]
pub async fn get_api_key_status() -> Result<AllApiKeyStatus, String> {
    Ok(AllApiKeyStatus {
        deepgram: key_status("deepgram"),
        anthropic: key_status("anthropic"),
        openai: key_status("openai"),
        google: key_status("google"),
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
