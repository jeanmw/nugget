use serde::{Deserialize, Serialize};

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
pub struct ApiKeyStatusDto {
    pub deepgram: bool,
    pub anthropic: bool,
    pub openai: bool,
    pub google: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ShareResult {
    pub url: String,
}

#[tauri::command]
pub async fn start_session(_params: StartSessionParams) -> Result<SessionDto, String> {
    // TODO: wire to audio + transcribe + coach loop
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

#[tauri::command]
pub async fn save_api_key(_provider: String, _key: String) -> Result<(), String> {
    todo!()
}

#[tauri::command]
pub async fn get_api_key_status() -> Result<ApiKeyStatusDto, String> {
    Ok(ApiKeyStatusDto {
        deepgram: false,
        anthropic: false,
        openai: false,
        google: false,
    })
}
