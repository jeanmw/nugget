use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelsConfig {
    pub live_provider: String,
    pub live_model: String,
    pub audit_provider: String,
    pub audit_model: String,
}

impl Default for ModelsConfig {
    fn default() -> Self {
        Self {
            live_provider: "anthropic".into(),
            live_model: "claude-haiku-4-5".into(),
            audit_provider: "anthropic".into(),
            audit_model: "claude-sonnet-4-6".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptionConfig {
    pub provider: String,
    pub model: String,
    pub zero_retention: bool,
}

impl Default for TranscriptionConfig {
    fn default() -> Self {
        Self {
            provider: "deepgram".into(),
            model: "nova-3".into(),
            zero_retention: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoachConfig {
    pub tick_seconds: u32,
    pub nudge_style: String,
}

impl Default for CoachConfig {
    fn default() -> Self {
        Self {
            tick_seconds: 12,
            nudge_style: "direct".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    pub theme: String,
    pub pill_position: String,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            pill_position: "top-right".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyConfig {
    pub persist_raw_audio: bool,
    pub share_anonymized_metrics: bool,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            persist_raw_audio: false,
            share_anonymized_metrics: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Settings {
    pub models: ModelsConfig,
    pub transcription: TranscriptionConfig,
    pub coach: CoachConfig,
    pub ui: UiConfig,
    pub privacy: PrivacyConfig,
}

pub fn load_or_default(_app_data_dir: PathBuf) -> Result<Settings> {
    // TODO: read settings.json from app_data_dir, fall back to defaults on missing.
    Ok(Settings::default())
}
