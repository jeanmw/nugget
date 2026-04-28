//! Telemetry event allow-list. Every variant has typed, non-string-content
//! attrs — there is no `String` field on any variant where transcript /
//! audit / nudge / prompt content could leak. Adding a new variant must
//! preserve that property.

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionSource {
    Live,
    File,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioLayout {
    StereoMicSystem,
    Mono,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderSurface {
    Transcribe,
    LiveCoach,
    Guidance,
    Audit,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppLaunchedAttrs {
    pub first_launch: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionStartedAttrs {
    pub source: SessionSource,
    pub audio_layout: AudioLayout,
    pub platform_audio_fallback: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionEndedAttrs {
    pub duration_sec: u32,
    pub nudge_count: u32,
    pub dismissed_count: u32,
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditGeneratedAttrs {
    pub duration_ms: u32,
    /// Short identifier of the model used (e.g. `claude-sonnet-4-6`,
    /// `deepseek-v4`). Provider-side; never the prompt or response.
    pub model: String,
    pub success: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderErrorAttrs {
    pub surface: ProviderSurface,
    /// A short snake_case error code we choose ourselves (e.g.
    /// `rate_limited`, `auth_failed`, `network_timeout`). Never an
    /// upstream error message — those can carry stack frames or
    /// account identifiers.
    pub code: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ModelUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    /// Subset of `prompt_tokens` that hit the provider's prompt cache.
    /// Useful as a COGS proxy: cached tokens are billed at ~10% of the
    /// uncached rate on Anthropic, free on DeepSeek's automatic context
    /// caching. Zero if the provider didn't report cache stats.
    pub cached_tokens: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelCallCompletedAttrs {
    pub surface: ProviderSurface,
    pub model: String,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub cached_tokens: u32,
    pub latency_ms: u32,
    pub success: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingsChangedAttrs {
    /// Snake_case key path of the toggle that changed (e.g.
    /// `coach.tick_seconds`, `privacy.share_anonymized_metrics`). The
    /// *value* is never sent — only `has_value` (whether it's now
    /// non-default / non-empty) for the few keys where that's
    /// meaningful.
    pub key: String,
    pub has_value: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "attrs", rename_all = "snake_case")]
pub enum Event {
    AppLaunched(AppLaunchedAttrs),
    SessionStarted(SessionStartedAttrs),
    SessionEnded(SessionEndedAttrs),
    AuditGenerated(AuditGeneratedAttrs),
    ProviderError(ProviderErrorAttrs),
    SettingsChanged(SettingsChangedAttrs),
    /// One per LLM call (live coach, guidance, audit, ask). Carries
    /// only token counts + latency + success — never prompt or
    /// completion text. Cached tokens are reported when the provider
    /// gives them; zero otherwise. The COGS signal we use to spot
    /// regressions in prompt-caching hit rate without hitting the
    /// provider dashboard.
    ModelCallCompleted(ModelCallCompletedAttrs),
    /// Sent once when the user disables `share_anonymized_metrics`.
    /// Bypasses the enabled-flag gate in TelemetryClient::emit so the
    /// backend learns about the opt-out.
    MetricsOptOut {},
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json_of<T: Serialize>(v: &T) -> serde_json::Value {
        serde_json::to_value(v).unwrap()
    }

    #[test]
    fn session_started_serialises_with_typed_attrs() {
        let ev = Event::SessionStarted(SessionStartedAttrs {
            source: SessionSource::Live,
            audio_layout: AudioLayout::StereoMicSystem,
            platform_audio_fallback: false,
        });
        let v = json_of(&ev);
        assert_eq!(v["type"], "session_started");
        assert_eq!(v["attrs"]["source"], "live");
        assert_eq!(v["attrs"]["audio_layout"], "stereo_mic_system");
        assert_eq!(v["attrs"]["platform_audio_fallback"], false);
    }

    #[test]
    fn metrics_opt_out_carries_empty_attrs() {
        let v = json_of(&Event::MetricsOptOut {});
        assert_eq!(v["type"], "metrics_opt_out");
        // Empty struct variant serialises to `attrs: {}` so the wire
        // shape is uniform with the rest of the enum and the backend
        // Zod schema can require attrs unconditionally.
        assert_eq!(v["attrs"], serde_json::json!({}));
    }

    #[test]
    fn provider_error_uses_short_codes() {
        let ev = Event::ProviderError(ProviderErrorAttrs {
            surface: ProviderSurface::Transcribe,
            code: "rate_limited".into(),
        });
        let v = json_of(&ev);
        assert_eq!(v["attrs"]["surface"], "transcribe");
        assert_eq!(v["attrs"]["code"], "rate_limited");
    }

    #[test]
    fn audit_generated_records_model_string() {
        let ev = Event::AuditGenerated(AuditGeneratedAttrs {
            duration_ms: 4321,
            model: "deepseek-v4".into(),
            success: true,
        });
        let v = json_of(&ev);
        assert_eq!(v["attrs"]["duration_ms"], 4321);
        assert_eq!(v["attrs"]["model"], "deepseek-v4");
    }
}
