//! User-facing configuration persisted as JSON in the app data dir.
//!
//! Per-surface model assignments used to live here; they now live on the
//! backend (admin-managed via `/admin/models`) and the desktop fetches
//! them via `/v1/models/config` at session start. Settings.json keeps
//! only behavior toggles and the founder profile — nothing about which
//! LLM gets called or any API keys (Deepgram key is in tauri-plugin-store).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const SETTINGS_FILENAME: &str = "settings.json";

/// Bumped when a persisted default needs a one-time rewrite on load.
/// `save()` materializes every field to disk, so changing a `Default`
/// impl alone never reaches existing installs — their settings.json
/// already carries the old value.
///
/// History:
/// - 0 → 1: `transcription.provider` default flipped `deepgram` →
///   `speechmatics` (Phase 3 of the diarization migration). The setting
///   has no UI, so a stored "deepgram" at version 0 is a materialized
///   default from an older build, never a user choice — rewrite it.
///   A hand-edit back to "deepgram" AFTER migration (version already 1)
///   is respected: it's the debugging escape hatch.
pub const SETTINGS_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptionConfig {
    pub provider: String,
    pub model: String,
    pub zero_retention: bool,
}

impl Default for TranscriptionConfig {
    fn default() -> Self {
        Self {
            // Phase 3 (2026-07-16): Speechmatics channel_and_speaker is the
            // default for stereo sessions. connect_transcription still
            // routes mono capture / file replay to Deepgram, and falls
            // back to Deepgram on token/connect failure (sm_fallback).
            provider: "speechmatics".into(),
            model: "nova-3".into(),
            zero_retention: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoachConfig {
    pub tick_seconds: u32,
    pub nudge_style: String,
    /// When true, every coach nudge AND every guidance card also fires
    /// a native OS notification in addition to the in-app pill and
    /// right-gutter card. Useful when the user is actively
    /// screen-sharing or has Nugget behind the video-call window.
    /// Independent of `meeting_detection.enabled` — the two toggles
    /// govern different notification classes.
    #[serde(default)]
    pub coach_notifications: bool,
    /// When true, the pre-summarized session context (prospect + call notes,
    /// files, URLs) is injected into the live coach and guidance prompts.
    /// Default ON — flip to OFF to A/B test context injection quality.
    /// Summarization still runs and stores the result; only injection skips.
    #[serde(default = "default_true")]
    pub use_call_context_for_coaching: bool,
    /// General-mode sessions run the post-call classifier on the live
    /// transcript and, at high confidence, silently hand off to the
    /// detected coach (curated built-in → the user's own custom modes →
    /// generated). First selection only; no re-routing mid-call
    /// (deliberate — see docs/DECISIONS.md 2026-07-08). Default ON since
    /// Pass 3 acceptance (2026-07-08) — disable in Settings.
    #[serde(default = "default_true")]
    pub auto_select_coach: bool,
}

fn default_true() -> bool {
    true
}

impl Default for CoachConfig {
    fn default() -> Self {
        Self {
            tick_seconds: 12,
            nudge_style: "direct".into(),
            coach_notifications: false,
            use_call_context_for_coaching: true,
            auto_select_coach: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    pub theme: String,
    pub pill_position: String,
    /// How coaching surfaces during a live call: "full" keeps the normal
    /// app window (transcript + ask + feed), "compact" tucks the main
    /// window away and floats a tiny always-on-top nudges-only overlay.
    /// Defaults to "compact" — the unobtrusive floating overlay is the
    /// intended default experience; users can switch to "full" in Settings.
    #[serde(default = "default_coaching_window_mode")]
    pub coaching_window_mode: String,
    /// When true, the OS relaunches Nugget at login (hidden, straight to
    /// the tray) so the calendar + meeting-detector pollers keep running
    /// and pre-meeting reminders survive a reboot. Off by default —
    /// opt-in in Settings. Never auto-starts a recording. Registered via
    /// tauri-plugin-autostart; the OS login-item state is reconciled to
    /// this flag on every launch (see `lib.rs` setup).
    #[serde(default)]
    pub start_at_login: bool,
}

fn default_coaching_window_mode() -> String {
    "compact".into()
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "light".into(),
            pill_position: "top-right".into(),
            coaching_window_mode: default_coaching_window_mode(),
            start_at_login: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyConfig {
    pub persist_raw_audio: bool,
    /// Anonymous, metrics-only telemetry — counts, durations, error
    /// codes. Never carries transcript / audit / nudge content. Default
    /// is on; the frontend gates `metrics_disclosure_acknowledged` to
    /// surface the toggle on first launch so users can flip it before
    /// any event is sent.
    pub share_anonymized_metrics: bool,
    /// Stable anonymous identifier for this install, generated once on
    /// first load and never rotated. Used as the only key on backend
    /// metrics — no email, no device fingerprint.
    #[serde(default)]
    pub install_id: Option<String>,
    /// Set to true the first time the user makes a choice in the
    /// metrics-disclosure modal (either way). The frontend uses this
    /// to decide whether to show the modal.
    #[serde(default)]
    pub metrics_disclosure_acknowledged: bool,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            persist_raw_audio: false,
            share_anonymized_metrics: true,
            install_id: None,
            metrics_disclosure_acknowledged: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingDetectionConfig {
    pub enabled: bool,
    /// When true, a soft-stop banner with a 60s countdown appears in the
    /// live session view shortly after the detected meeting window goes
    /// away (`meeting:ended` from the detector). Defaults to true.
    /// Suppressed while a transcript utterance has arrived recently —
    /// see LiveSession's recent-speech guard.
    #[serde(default = "default_auto_stop_on_end")]
    pub auto_stop_on_end: bool,
    /// Hard upper bound on a single recording session, in hours. None
    /// disables the cap. Independent of `auto_stop_on_end` — fires from
    /// a per-session watchdog spawned in start_*_session, regardless of
    /// what the meeting detector does. Defaults to 4 hours.
    #[serde(default = "default_max_session_hours")]
    pub max_session_hours: Option<u32>,
}

fn default_auto_stop_on_end() -> bool {
    true
}

fn default_max_session_hours() -> Option<u32> {
    Some(4)
}

/// Tracks user acceptance of the Terms of Service and Privacy Policy.
/// Bump CURRENT_TOS_VERSION / CURRENT_PP_VERSION when the documents
/// change — the frontend compares these against the stored values and
/// re-shows the acceptance gate when they diverge.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LegalConfig {
    #[serde(default)]
    pub tos_accepted_version: Option<String>,
    #[serde(default)]
    pub pp_accepted_version: Option<String>,
    #[serde(default)]
    pub tos_accepted_at: Option<String>,
}

/// Founder profile carried with every session — what the user is
/// building, who it's for, what they're currently investigating.
/// Lives in Settings (stable across sessions, edited rarely) so it's
/// safe to fold into the static SYSTEM_PROMPT once per session. The
/// prompt cache will hit on every tick within a session as long as the
/// founder doesn't edit Settings mid-call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FounderConfig {
    #[serde(default)]
    pub what_youre_working_on: Option<String>,
    /// First name shown in email sign-offs. When None, sign-off is "Thanks,"
    /// with no name — the model must not invent one.
    #[serde(default)]
    pub founder_name: Option<String>,
    /// The founder's own company/product site, as typed (URL or bare domain;
    /// normalized at use). Identifies the founder's OWN domain so cross-call
    /// keying can exclude it, which previously depended on a connected
    /// Google Calendar account (see `coach::crosscall::derive_counterpart_domain`).
    /// Also the source URL for `website_context` below, fetched on demand
    /// rather than automatically — see that field for why the extraction
    /// reaches the coach and this typed field still does not.
    #[serde(default)]
    pub website: Option<String>,
    /// Other addresses that are also the founder — a personal account that
    /// lands on invites, a second work address. Excluded from counterpart
    /// derivation exactly like the connected Google account. Without this,
    /// a founder whose calendar is connected as one identity and who is
    /// invited as another has their OWN address chosen as the counterpart.
    #[serde(default)]
    pub other_emails: Vec<String>,
    /// Extraction of the founder's own site, fetched on demand from Settings
    /// and edited by the founder before it is ever used. Editable by design:
    /// a marketing site is positioning copy, so a human filter sits between
    /// the page and the prompt.
    #[serde(default)]
    pub website_context: Option<String>,
    #[serde(default)]
    pub website_context_fetched_at: Option<String>,
    /// The URL the extraction above was actually fetched from. Compared
    /// against `website` to detect that the founder changed their site after
    /// fetching, which leaves text describing a company they no longer run
    /// flowing into every call. Deliberately NOT used to auto-clear or
    /// auto-refetch: both would wipe the founder's hand edits, and those
    /// edits are what keep marketing copy out of the prompt.
    #[serde(default)]
    pub website_context_source: Option<String>,
    /// Whether the extraction rides along on calls. Defaults true and stays
    /// inert until something is actually fetched.
    #[serde(default = "default_true")]
    pub include_website_context: bool,
}

impl Default for FounderConfig {
    // `#[serde(default = "...")]` does not feed the `Default` derive, so a
    // derived impl would silently disagree with a deserialized value here
    // (false vs. true). Both construction paths must agree the toggle
    // starts on, or the toggle reads as broken the first time someone
    // builds a fresh FounderConfig in Rust instead of loading one from disk.
    fn default() -> Self {
        Self {
            what_youre_working_on: None,
            founder_name: None,
            website: None,
            other_emails: Vec::new(),
            website_context: None,
            website_context_fetched_at: None,
            website_context_source: None,
            include_website_context: true,
        }
    }
}

impl Default for MeetingDetectionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_stop_on_end: default_auto_stop_on_end(),
            max_session_hours: default_max_session_hours(),
        }
    }
}

/// Opt-in Google Calendar integration (proactive pre-meeting reminders).
/// Only non-secret UI/behavior state lives here — the OAuth token is
/// backend-only. `connected` + `google_email` mirror the backend for the
/// Settings pill; the poller relies on the backend's /events response for
/// the real connection state, not these flags.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleCalendarConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub google_email: Option<String>,
    #[serde(default = "default_reminder_lead_seconds")]
    pub reminder_lead_seconds: u32,
    /// "Don't show again" — permanently suppresses the connect-prompt banner.
    #[serde(default)]
    pub connect_prompt_dismissed: bool,
    /// Epoch ms until which the connect-prompt banner is snoozed (the ✕
    /// action). None → not snoozed.
    #[serde(default)]
    pub connect_prompt_snooze_until: Option<i64>,
}

fn default_reminder_lead_seconds() -> u32 {
    300
}

impl Default for GoogleCalendarConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            connected: false,
            google_email: None,
            reminder_lead_seconds: default_reminder_lead_seconds(),
            connect_prompt_dismissed: false,
            connect_prompt_snooze_until: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationsConfig {
    pub google_calendar: GoogleCalendarConfig,
}

/// Practice Mode (spoken AI roleplay). Default ON as of the Pass-2
/// dogfood release (2026-07-15): the Home "Practice" entry and
/// `start_practice_session` are available to everyone on the build.
/// (It was OFF through the walking-skeleton phase.) An explicit
/// `practice.enabled: false` in settings.json still wins.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PracticeConfig {
    pub enabled: bool,
    /// Built-in archetype ids the user has "deleted" from the setup
    /// picker. Archetypes are compiled-in fixtures, so hiding is the
    /// per-install way to remove one; it's reversible from the
    /// "recently deleted" restore affordance (unhide).
    #[serde(default)]
    pub hidden_archetypes: Vec<String>,
}

impl Default for PracticeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hidden_archetypes: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Migration marker — see [`SETTINGS_VERSION`]. Files written before
    /// the field existed deserialize to 0 (pre-Phase-3).
    pub settings_version: u32,
    pub transcription: TranscriptionConfig,
    pub coach: CoachConfig,
    pub ui: UiConfig,
    pub privacy: PrivacyConfig,
    pub meeting_detection: MeetingDetectionConfig,
    pub integrations: IntegrationsConfig,
    pub founder: FounderConfig,
    pub legal: LegalConfig,
    pub practice: PracticeConfig,
}

/// One-time rewrites of stored materialized defaults. Runs on every load;
/// a no-op once `settings_version` is current. Returns true when anything
/// changed and the file should be re-persisted.
fn migrate(settings: &mut Settings) -> bool {
    if settings.settings_version >= SETTINGS_VERSION {
        return false;
    }
    if settings.settings_version < 1 && settings.transcription.provider == "deepgram" {
        // Never a user choice (no UI) — flip the stale materialized default.
        settings.transcription.provider = "speechmatics".into();
        tracing::info!("settings migration: transcription.provider deepgram -> speechmatics (Phase 3)");
    }
    settings.settings_version = SETTINGS_VERSION;
    true
}

pub fn settings_path(app_data_dir: &PathBuf) -> PathBuf {
    app_data_dir.join(SETTINGS_FILENAME)
}

/// Load settings from disk, falling back to defaults on a missing or
/// unparseable file. Corrupted files are logged and ignored — better to
/// start with sane defaults than refuse to launch.
///
/// Backfills `privacy.install_id` with a fresh UUID if missing and
/// persists it before returning, so callers can rely on it being set.
pub fn load_or_default(app_data_dir: PathBuf) -> Result<Settings> {
    let path = settings_path(&app_data_dir);
    let mut settings = if !path.exists() {
        Settings::default()
    } else {
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Settings>(&bytes) {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!(
                        "settings.json exists but couldn't parse ({e}) — using defaults. \
                         Any previously saved values will be overwritten on the next save."
                    );
                    Settings::default()
                }
            },
            Err(e) => {
                tracing::warn!("failed to read settings.json ({e}), using defaults");
                Settings::default()
            }
        }
    };

    let mut needs_save = migrate(&mut settings);

    if settings.privacy.install_id.is_none() {
        settings.privacy.install_id = Some(uuid::Uuid::new_v4().to_string());
        needs_save = true;
    }

    if needs_save {
        if let Err(e) = save(&app_data_dir, &settings) {
            tracing::warn!("failed to persist settings migration/install_id ({e})");
        }
    }

    Ok(settings)
}

/// Write settings to disk, creating parent dirs as needed. Uses an
/// atomic swap (write to tmp, rename) so a crashed write can't leave
/// us with a zero-byte settings.json.
pub fn save(app_data_dir: &PathBuf, settings: &Settings) -> Result<()> {
    std::fs::create_dir_all(app_data_dir)
        .with_context(|| format!("creating {}", app_data_dir.display()))?;
    let final_path = settings_path(app_data_dir);
    let tmp_path = final_path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(settings).context("serializing settings")?;
    std::fs::write(&tmp_path, &bytes).with_context(|| format!("writing {}", tmp_path.display()))?;
    std::fs::rename(&tmp_path, &final_path).with_context(|| {
        format!(
            "renaming {} -> {}",
            tmp_path.display(),
            final_path.display()
        )
    })?;
    Ok(())
}

/// Deep-merge the `patch` JSON object into `base` so the frontend can
/// send "just the keys that changed" without blowing away the rest of
/// settings.json. Scalars and arrays are replaced; objects are merged
/// recursively.
pub fn merge_json(base: &mut serde_json::Value, patch: serde_json::Value) {
    use serde_json::Value;
    match (base, patch) {
        (Value::Object(base_map), Value::Object(patch_map)) => {
            for (k, v) in patch_map {
                if let Some(existing) = base_map.get_mut(&k) {
                    merge_json(existing, v);
                } else {
                    base_map.insert(k, v);
                }
            }
        }
        (slot, patch) => {
            *slot = patch;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Default ON since Pass 3 acceptance (2026-07-08): pre-existing
    /// settings.json files without the field deserialize to on — users who
    /// explicitly turned it off keep their stored false.
    #[test]
    fn auto_select_coach_defaults_on_and_tolerates_missing_field() {
        assert!(CoachConfig::default().auto_select_coach);
        let legacy = r#"{"tick_seconds":12,"nudge_style":"direct"}"#;
        let parsed: CoachConfig = serde_json::from_str(legacy).unwrap();
        assert!(parsed.auto_select_coach);
        let explicit_off =
            r#"{"tick_seconds":12,"nudge_style":"direct","auto_select_coach":false}"#;
        let parsed: CoachConfig = serde_json::from_str(explicit_off).unwrap();
        assert!(!parsed.auto_select_coach);
    }

    /// Phase 3 of the diarization migration (2026-07-16): Speechmatics is
    /// the default provider for fresh installs.
    #[test]
    fn fresh_default_provider_is_speechmatics() {
        assert_eq!(TranscriptionConfig::default().provider, "speechmatics");
    }

    /// `#[serde(default = "default_true")]` does not feed a `Default` derive,
    /// so a plain `#[derive(Default)]` FounderConfig would silently disagree
    /// with one deserialized from a file missing the field. Both
    /// construction paths must land on true.
    #[test]
    fn website_context_toggle_defaults_on_from_both_construction_paths() {
        assert!(FounderConfig::default().include_website_context);
        let legacy = r#"{"what_youre_working_on":"Building a notetaker"}"#;
        let parsed: FounderConfig = serde_json::from_str(legacy).unwrap();
        assert!(parsed.include_website_context);
        let explicit_off = r#"{"include_website_context":false}"#;
        let parsed: FounderConfig = serde_json::from_str(explicit_off).unwrap();
        assert!(!parsed.include_website_context);
    }

    fn load_from_json(dir: &std::path::Path, json: &str) -> Settings {
        std::fs::write(dir.join(SETTINGS_FILENAME), json).unwrap();
        load_or_default(dir.to_path_buf()).unwrap()
    }

    /// A version-0 file carrying "deepgram" is a materialized default from
    /// a pre-Phase-3 build (the setting has no UI) — it migrates to
    /// speechmatics once and persists the rewrite.
    #[test]
    fn v0_materialized_deepgram_migrates_to_speechmatics() {
        let dir = tempfile::tempdir().unwrap();
        let s = load_from_json(
            dir.path(),
            r#"{"transcription":{"provider":"deepgram","model":"nova-3","zero_retention":true}}"#,
        );
        assert_eq!(s.transcription.provider, "speechmatics");
        assert_eq!(s.settings_version, SETTINGS_VERSION);

        // The rewrite is persisted: reloading keeps the migrated value.
        let reloaded = load_or_default(dir.path().to_path_buf()).unwrap();
        assert_eq!(reloaded.transcription.provider, "speechmatics");
        assert_eq!(reloaded.settings_version, SETTINGS_VERSION);
    }

    /// A hand-edit back to "deepgram" AFTER migration (version already
    /// current) is an explicit choice — the debugging escape hatch — and
    /// must survive reloads.
    #[test]
    fn post_migration_explicit_deepgram_is_respected() {
        let dir = tempfile::tempdir().unwrap();
        let s = load_from_json(
            dir.path(),
            &format!(
                r#"{{"settings_version":{SETTINGS_VERSION},"transcription":{{"provider":"deepgram","model":"nova-3","zero_retention":true}}}}"#
            ),
        );
        assert_eq!(s.transcription.provider, "deepgram");
    }

    /// A v0 file already on speechmatics (dogfood hand-edits) keeps its
    /// provider; only the version marker moves.
    #[test]
    fn v0_speechmatics_keeps_provider_and_bumps_version() {
        let dir = tempfile::tempdir().unwrap();
        let s = load_from_json(
            dir.path(),
            r#"{"transcription":{"provider":"speechmatics","model":"nova-3","zero_retention":true}}"#,
        );
        assert_eq!(s.transcription.provider, "speechmatics");
        assert_eq!(s.settings_version, SETTINGS_VERSION);
    }
}
