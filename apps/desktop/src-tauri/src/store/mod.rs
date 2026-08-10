// TODO: add field-level AES-GCM encryption before private beta
// (plaintext columns are fine for dogfooding)

use anyhow::{Context, Result};
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

pub mod auth_token;
pub mod crypto;
pub mod custom_modes;
pub mod migrate_legacy;
pub mod practice_personas;
pub mod settings;

/// Where debug builds keep dev-only copies of the keychain-managed
/// secrets (master DB key, activation auth token). Release builds never
/// touch this — they go through the OS keychain. Mirrors `app_log_dir`
/// in `lib.rs` so we don't need an `AppHandle` to compute the path.
#[cfg(debug_assertions)]
pub fn dev_secrets_dir() -> PathBuf {
    const APP_ID: &str = "com.nugget.app";
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".local").join("share"))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(APP_ID).join("dev-secrets")
}

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT 'Untitled session',
    started_at TEXT NOT NULL,
    ended_at TEXT,
    duration_sec INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'recording',
    nudge_count INTEGER NOT NULL DEFAULT 0,
    coach_drop_counts_json TEXT
);

CREATE TABLE IF NOT EXISTS session_attachments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    -- Deprecated: no longer written for new attachments; old rows keep their value harmlessly.
    bucket TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    mime_type TEXT NOT NULL DEFAULT '',
    size_bytes INTEGER NOT NULL DEFAULT 0,
    data_path TEXT,
    url TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_attachments_session ON session_attachments(session_id);

CREATE TABLE IF NOT EXISTS utterances (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    speaker TEXT NOT NULL,
    text TEXT NOT NULL,
    t_start REAL NOT NULL,
    t_end REAL NOT NULL,
    is_final INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS idx_utterances_session ON utterances(session_id);

CREATE TABLE IF NOT EXISTS nudges (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    emoji TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT '',
    text TEXT NOT NULL,
    severity TEXT NOT NULL,
    rule TEXT NOT NULL,
    evidence_quote TEXT NOT NULL DEFAULT '',
    t_anchor REAL NOT NULL DEFAULT 0,
    created_at TEXT,
    dismissed INTEGER NOT NULL DEFAULT 0,
    expanded INTEGER NOT NULL DEFAULT 0,
    nudge_type TEXT,
    suppressed TEXT,
    wanted_live INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_nudges_session ON nudges(session_id);

CREATE TABLE IF NOT EXISTS audits (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    audit_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audits_session ON audits(session_id);

CREATE TABLE IF NOT EXISTS guidance_cards (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    emoji TEXT NOT NULL,
    text TEXT NOT NULL,
    evidence_quote TEXT NOT NULL DEFAULT '',
    t_anchor REAL NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    dismissed INTEGER NOT NULL DEFAULT 0,
    suppressed TEXT,
    wanted_live INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_guidance_session ON guidance_cards(session_id);

CREATE TABLE IF NOT EXISTS session_asks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    question TEXT NOT NULL,
    answer TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_session_asks_session ON session_asks(session_id);

CREATE TABLE IF NOT EXISTS event_prep (
    event_id TEXT PRIMARY KEY,
    notes TEXT,
    company_domain TEXT,
    counterpart_disabled INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);
"#;

fn default_mode() -> String {
    "discovery".to_string()
}

// ── DTOs returned from Store queries ─────────────────────────────────

/// One rule that recurred across a mode's calls, with a little evidence.
#[derive(Debug, Clone, Serialize)]
pub struct RecurringRule {
    /// The coach's rule identifier. Human-readable for some modes
    /// ("pitching instead of exploring"), an opaque id for others ("VC-06") —
    /// the phrasing pass falls back to the examples when it's opaque.
    pub rule: String,
    /// Total times it fired across all of that mode's calls.
    pub fires: i64,
    /// How many DISTINCT calls it hit. The ranking key.
    pub calls: i64,
    /// Up to three recent transcript quotes that triggered it.
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentRow {
    pub id: i64,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub bucket: String,
    pub kind: String,
    pub name: String,
    #[serde(rename = "mimeType")]
    pub mime_type: String,
    #[serde(rename = "sizeBytes")]
    pub size_bytes: i64,
    #[serde(rename = "dataPath")]
    pub data_path: Option<String>,
    pub url: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    /// Extracted page content for a `url` attachment, written by the
    /// background ingestion in `attach_url_to_session`. `None` means not
    /// fetched yet, or the page carried nothing usable — either way the
    /// session summarizer falls back to sending the bare URL, which is
    /// what it did for every attachment before ingestion existed.
    #[serde(default)]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    #[serde(rename = "startedAt")]
    pub started_at: String,
    #[serde(rename = "endedAt")]
    pub ended_at: Option<String>,
    #[serde(rename = "durationSec")]
    pub duration_sec: i64,
    pub status: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(rename = "nudgeCount")]
    pub nudge_count: i64,
    /// Nudges with severity == "critical" — distinct from `nudge_count`
    /// which includes positive "suggestion" nudges. Surfaced as the
    /// "flags" signal in the sessions dashboard.
    #[serde(rename = "criticalFlagCount")]
    pub critical_flag_count: i64,
    /// The single most-fired `nudge.rule` for this session, or None if
    /// the session had no nudges. Drives the flag-chip filter on the
    /// Sessions view.
    #[serde(rename = "topFlag")]
    pub top_flag: Option<String>,
    /// Composite discovery score derived from the latest audit's
    /// scorecard: (specificity + past_evidence - leading_q_rate -
    /// hypothetical_acceptance_rate) / 2, scaled to 0-100. None if
    /// the session has no audit yet. Deliberately excludes talk-ratio
    /// — the UI doesn't surface that dimension.
    #[serde(rename = "compositeScore")]
    pub composite_score: Option<f64>,
    /// Label of the live-generated coach that ran this session (the
    /// stored mode stays "general" for generated swaps, so this is the
    /// only durable record of what actually coached the call). None for
    /// every other session.
    #[serde(rename = "autoCoachLabel", default)]
    pub auto_coach_label: Option<String>,
    /// Spoken AI-roleplay session (Practice Mode). Segments analytics
    /// and routes the report without a classification pass.
    #[serde(rename = "isPractice", default)]
    pub is_practice: bool,
}

/// Minimal session metadata read when deciding whether a recently-ended (or
/// orphaned) session can be reopened and resumed as the same session. Numeric
/// + enum-ish fields only — no transcript content.
#[derive(Debug, Clone)]
pub struct SessionEndMeta {
    pub status: String,
    pub ended_at: Option<String>,
    pub started_at: String,
    pub mode: String,
    pub duration_sec: i64,
    /// Practice sessions can never resume after a stop: resume re-enters the
    /// live-call path, which has no counterpart engine to respawn.
    pub is_practice: bool,
}

/// Numeric-only aggregates for the `session_ended` telemetry event.
/// Never carries nudge or card text.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionTelemetryCounts {
    pub nudge_count: u32,
    /// Guidance-card dismissals — NOT nudges. The telemetry key
    /// `dismissed_count` predates nudge dismiss and keeps this meaning.
    pub dismissed_count: u32,
    pub nudge_dismissed_count: u32,
    pub nudge_expanded_count: u32,
}

/// A `status = 'recording'` row, as read at launch by the orphan-recovery
/// scan. Not every recording row is actually orphaned — the caller still
/// has to filter out ids present in the in-memory session map — so this is
/// deliberately just the raw rows, not a verdict.
#[derive(Debug, Clone)]
pub struct RecordingSessionRow {
    pub id: String,
    pub title: String,
    pub started_at: String,
    /// Lets the orphan-recovery UI offer close-out only (no Resume) for
    /// orphaned practice sessions — see `SessionEndMeta::is_practice`.
    pub is_practice: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UtteranceRow {
    pub id: i64,
    pub speaker: String,
    pub text: String,
    #[serde(rename = "tStart")]
    pub t_start: f64,
    #[serde(rename = "tEnd")]
    pub t_end: f64,
    #[serde(rename = "isFinal")]
    pub is_final: bool,
    /// 1-based distinct remote speaker index (Phase 2). `None` for the founder,
    /// single-remote calls, and pre-Phase-2 rows.
    #[serde(rename = "remoteLabel")]
    pub remote_label: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NudgeRow {
    pub id: i64,
    pub emoji: String,
    /// Short category prefix (e.g. "Pitching"). Empty for nudges
    /// captured before beta.21 — the UI tolerates that.
    #[serde(default)]
    pub label: String,
    pub text: String,
    pub severity: String,
    pub rule: String,
    #[serde(rename = "evidenceQuote")]
    pub evidence_quote: String,
    #[serde(rename = "tAnchor")]
    pub t_anchor: f64,
    /// Typed-vocabulary slug ("pacing"|"commit"|"pin"|"unanswered"|"flag").
    /// `None` for pre-Track-A rows, General observations and lexical
    /// count-updates. Post-Track-A, severity is the TIER (interrupt vs
    /// ambient) — violation-vs-positive semantics for review styling key
    /// on this field + the rule id, not on severity.
    #[serde(rename = "nudgeType", default)]
    pub nudge_type: Option<String>,
    /// Drop-reason slug when this item never surfaced live ("cadence"|
    /// "similar"|"anchor"). NULL = the founder saw it. Review shows
    /// suppressed items in their own section, never inline.
    #[serde(default)]
    pub suppressed: Option<String>,
    /// Review-surface "I'd have wanted this live" tap.
    #[serde(rename = "wantedLive", default)]
    pub wanted_live: bool,
}

/// Serde default for `GuidanceCardRow::priority` — old rows (persisted
/// before the column existed) and any payload omitting it read back as
/// "normal", never "high". The DB column also defaults to 'normal'.
fn default_normal_priority() -> String {
    "normal".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuidanceCardRow {
    pub id: i64,
    pub kind: String,
    /// "high" | "normal" — model-assigned importance. Drives overlay/panel
    /// routing on the live + post-call surfaces.
    #[serde(default = "default_normal_priority")]
    pub priority: String,
    pub emoji: String,
    /// Family title (same four-word vocabulary as nudges). Empty on rows
    /// persisted before 2026-07-23 — the UI falls back to a kind-derived
    /// title.
    #[serde(default)]
    pub label: String,
    pub text: String,
    #[serde(rename = "evidenceQuote")]
    pub evidence_quote: String,
    #[serde(rename = "tAnchor")]
    pub t_anchor: f64,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    pub dismissed: bool,
    /// Drop-reason slug when the card never surfaced live ("cadence"|
    /// "similar"|"anchor"|"phase"|"secured"|"genre"). NULL = surfaced.
    #[serde(default)]
    pub suppressed: Option<String>,
    /// Review-surface "I'd have wanted this live" tap.
    #[serde(rename = "wantedLive", default)]
    pub wanted_live: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionAskRow {
    pub id: i64,
    pub question: String,
    pub answer: String,
    pub provider: String,
    pub model: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDetail {
    #[serde(flatten)]
    pub session: SessionSummary,
    pub utterances: Vec<UtteranceRow>,
    pub nudges: Vec<NudgeRow>,
    pub guidance: Vec<GuidanceCardRow>,
    pub asks: Vec<SessionAskRow>,
    /// Question checklist the founder set at session start. Empty when
    /// the founder skipped the plan.
    #[serde(rename = "callPlan")]
    pub call_plan: Vec<String>,
    /// Parallel covered-state array for each agenda question.
    #[serde(rename = "callPlanCovered")]
    pub call_plan_covered: Vec<bool>,
    /// Expected duration in seconds if the founder set one, else None.
    /// Used by the live coach for gentle pacing nudges.
    #[serde(rename = "plannedDurationSec")]
    pub planned_duration_sec: Option<i64>,
    #[serde(rename = "prospectContext")]
    pub prospect_context: Option<String>,
    #[serde(rename = "callContext")]
    pub call_context: Option<String>,
    /// All session attachments regardless of legacy bucket value.
    pub attachments: Vec<AttachmentRow>,
    /// The live-generated coach's compiled rulebook, serialized as
    /// `{"compiled": CompiledMode, "description": String}` at swap time —
    /// what the review page's "Save this coach" affordance consumes.
    /// Nulled after a successful save (button disappears; the label
    /// column above stays for display).
    #[serde(rename = "autoCoachJson", default)]
    pub auto_coach_json: Option<String>,
    /// Practice sessions only: the persona snapshot
    /// `{id, label, role, voice}` taken at session start.
    #[serde(rename = "practiceJson", default)]
    pub practice_json: Option<String>,
}

/// Summary of a session that has been planned but not yet recorded.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedSessionSummary {
    pub id: String,
    pub title: String,
    /// ISO-8601 timestamp of when the plan was created. Renamed
    /// `started_at` in the DB for schema uniformity; semantically
    /// it's "created at" until recording actually begins.
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(rename = "callPlan")]
    pub call_plan: Vec<String>,
    #[serde(rename = "plannedDurationSec")]
    pub planned_duration_sec: Option<i64>,
    #[serde(rename = "prospectContext")]
    pub prospect_context: Option<String>,
    #[serde(rename = "callContext")]
    pub call_context: Option<String>,
}

/// Pre-call notes attached to an upcoming calendar event before any session
/// row exists (calendar events themselves are ephemeral and never stored —
/// this is the only durable thing keyed by an event id).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventPrepRow {
    #[serde(rename = "eventId")]
    pub event_id: String,
    pub notes: Option<String>,
    #[serde(rename = "companyDomain")]
    pub company_domain: Option<String>,
    /// The founder switched cross-call memory off for this event. Distinct
    /// from a null company_domain, which means "derive it from the
    /// attendees" and is the default for every event.
    #[serde(rename = "counterpartDisabled")]
    pub counterpart_disabled: bool,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

/// One prior completed call matching a counterpart-company key, with the
/// latest audit JSON (if any) so the caller can extract its callSummary.
#[derive(Debug, Clone)]
pub struct CompanyCallRow {
    pub session_id: String,
    pub title: String,
    pub started_at: String,
    pub audit_json: Option<String>,
}

/// Parse a stored audit JSON and compute the composite discovery score
/// on a 0–100 scale. The formula is intentionally simple:
///
/// ```text
/// composite = ((specificity + past_evidence) -
///              (leading_q_rate + hypothetical_acceptance_rate)) / 2
/// scaled    = clamp(0, 100, (composite + 1) * 50)
/// ```
///
/// Talk-ratio is deliberately excluded — we surface it on the audit
/// page but don't want it driving the aggregate score that ranks
/// sessions (per product decision: it reads as finger-wagging).
/// Returns None if the audit JSON doesn't parse or the scorecard
/// block is missing, which naturally sorts to the bottom of the list.
/// SQLite doesn't support `ALTER TABLE ... ADD COLUMN IF NOT EXISTS`,
/// so we check pragma_table_info and add the column only when missing.
/// Keeps `init_schema` idempotent and safe to run on every startup,
/// including on databases created before a given column existed.
fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    column_type: &str,
) -> Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let existing: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .collect();
    if existing.iter().any(|c| c == column) {
        return Ok(());
    }
    conn.execute(
        &format!("ALTER TABLE {table} ADD COLUMN {column} {column_type}"),
        [],
    )?;
    tracing::info!(table, column, "migrated schema");
    Ok(())
}

/// Label separating notes added at start time from whatever the founder
/// already wrote on the Plan page. The summarizer reads the merged field as
/// prose, so the marker exists to keep the two authoring moments legible to
/// it (and to anyone reading the row back), not as a parseable delimiter.
const LATE_NOTES_LABEL: &str = "Added just before the call:";

/// Combine an existing `call_context` with notes arriving from a later start
/// path. Returns `None` when there is nothing new to write, which lets the
/// caller's `COALESCE` leave the column untouched.
///
/// Containment is checked before appending because the upcoming-call picker
/// PREFILLS its notes field from the same event prep the Rust side would
/// fall back to — without this, starting a plan from an untouched picker
/// would write the same paragraph twice.
fn merge_call_context(existing: Option<&str>, incoming: Option<&str>) -> Option<String> {
    let incoming = incoming.map(str::trim).filter(|s| !s.is_empty())?;
    let existing = existing.map(str::trim).filter(|s| !s.is_empty());
    match existing {
        None => Some(incoming.to_string()),
        Some(prior) if prior.contains(incoming) => None,
        Some(prior) => Some(format!("{prior}\n\n{LATE_NOTES_LABEL}\n{incoming}")),
    }
}

fn composite_from_audit_json(raw: &str) -> Option<f64> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let sc = v.get("scorecard")?;
    let good = sc.get("specificityScore")?.as_f64()? + sc.get("pastEvidenceScore")?.as_f64()?;
    let bad = sc.get("leadingQuestionRate")?.as_f64()?
        + sc.get("hypotheticalAcceptanceRate")?.as_f64()?;
    let composite = (good - bad) / 2.0; // range -1..1
    let scaled = ((composite + 1.0) * 50.0).clamp(0.0, 100.0);
    Some(scaled)
}

// ── Store ────────────────────────────────────────────────────────────

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn new(path: PathBuf) -> Result<Self> {
        let conn = Connection::open(&path)
            .with_context(|| format!("opening sqlite at {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn init_schema(&self) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute_batch(SCHEMA_SQL)?;
        // Additive migrations — SQLite can't `IF NOT EXISTS` on ALTER
        // TABLE ADD COLUMN, so we check pragma_table_info and add only
        // when the column is missing. Cheap and idempotent.
        add_column_if_missing(&conn, "sessions", "call_plan_json", "TEXT")?;
        add_column_if_missing(&conn, "sessions", "planned_duration_sec", "INTEGER")?;
        add_column_if_missing(&conn, "sessions", "prospect_context", "TEXT")?;
        add_column_if_missing(&conn, "sessions", "call_plan_covered_json", "TEXT")?;
        add_column_if_missing(&conn, "sessions", "call_context", "TEXT")?;
        // Generated once at session start from prospect/call attachments;
        // injected into the live coach and guidance prompts each tick.
        add_column_if_missing(&conn, "sessions", "live_context_summary", "TEXT")?;
        add_column_if_missing(&conn, "session_attachments", "summary", "TEXT")?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS trends_cache (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                fingerprint TEXT NOT NULL,
                report_json TEXT NOT NULL,
                generated_at TEXT NOT NULL
            )",
            [],
        )?;
        // Most-recent email draft per session: JSON blob {kind, subject, body, generated_at}.
        // Nullable; sessions without a draft show empty state.
        add_column_if_missing(&conn, "sessions", "last_email_draft", "TEXT")?;
        // 1-3 word category prefix shown ahead of nudge.text on the live
        // card (e.g. "Pitching", "Compliment", "Dig deeper"). Added in
        // beta.21. Default empty so old rows still render — UI falls
        // back to no prefix. Also in the base CREATE TABLE since the
        // Phase-0 instrumentation pass, so fresh installs no longer
        // depend on this migration running before insert_nudge; kept
        // here for upgrade-in-place DBs.
        add_column_if_missing(&conn, "nudges", "label", "TEXT NOT NULL DEFAULT ''")?;
        // Nudge measurement columns (Phase 0). created_at is nullable —
        // rows persisted before the column existed have no timestamp;
        // insert_nudge always writes one (same RFC3339 convention as
        // guidance_cards.created_at). dismissed/expanded record the
        // founder's interaction with the surfaced card.
        add_column_if_missing(&conn, "nudges", "created_at", "TEXT")?;
        add_column_if_missing(&conn, "nudges", "dismissed", "INTEGER NOT NULL DEFAULT 0")?;
        add_column_if_missing(&conn, "nudges", "expanded", "INTEGER NOT NULL DEFAULT 0")?;
        // Typed nudge vocabulary slug (Track A: "pacing"|"commit"|"pin"|
        // "unanswered"|"flag"). Nullable — General observations, lexical
        // count-updates and pre-Track-A rows have none.
        add_column_if_missing(&conn, "nudges", "nudge_type", "TEXT")?;
        // Suppressed-but-persisted items (Pass-2 dogfood ask: "the
        // suppressed nudges that are still worthwhile did not appear in
        // the transcript at all"). NULL = surfaced live; else the drop
        // reason slug ("cadence"|"similar"|"anchor"|"phase"|"secured").
        // wanted_live records the review-surface "I'd have wanted this
        // live" tap — preference data for future suppression tuning.
        add_column_if_missing(&conn, "nudges", "suppressed", "TEXT")?;
        add_column_if_missing(&conn, "nudges", "wanted_live", "INTEGER NOT NULL DEFAULT 0")?;
        add_column_if_missing(&conn, "guidance_cards", "suppressed", "TEXT")?;
        // Family title for cards (Pass-2.1: one vocabulary, every surface).
        add_column_if_missing(&conn, "guidance_cards", "label", "TEXT NOT NULL DEFAULT ''")?;
        add_column_if_missing(
            &conn,
            "guidance_cards",
            "wanted_live",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        // Per-session coach suppression-drop counts, serialized
        // `{"gate_nudge":n,"gate_guidance":n,"debounce":n,"dwell":n}` at
        // session stop. Nullable — sessions predating the column (or
        // without a coach layer, e.g. uncoached practice) have none.
        add_column_if_missing(&conn, "sessions", "coach_drop_counts_json", "TEXT")?;
        add_column_if_missing(
            &conn,
            "sessions",
            "mode",
            "TEXT NOT NULL DEFAULT 'discovery'",
        )?;
        add_column_if_missing(&conn, "sessions", "session_state_json", "TEXT")?;
        // Model-assigned guidance importance ("high" | "normal"). Added for
        // the surface gate + overlay routing; default 'normal' so older rows
        // never read back as high. See SurfaceGate in commands.rs.
        add_column_if_missing(
            &conn,
            "guidance_cards",
            "priority",
            "TEXT NOT NULL DEFAULT 'normal'",
        )?;
        // Why the session ended: user_stop | auto_stop | cap | orphan. Nullable
        // — rows finished before this column existed have no recorded reason.
        // Feeds resume-eligibility signals and auto-stop timing tuning.
        add_column_if_missing(&conn, "sessions", "end_reason", "TEXT")?;
        // Live-generated coach persistence (the stored mode stays "general"
        // for generated swaps): label for display, and the compiled rulebook
        // JSON that powers the post-call "Save this coach" affordance
        // (nulled after a save).
        add_column_if_missing(&conn, "sessions", "auto_coach_label", "TEXT")?;
        add_column_if_missing(&conn, "sessions", "auto_coach_json", "TEXT")?;
        // 1-based distinct remote speaker index (Speechmatics channel_and_speaker,
        // Phase 2). Nullable — founder rows, single-remote calls, and every row
        // written before this column are NULL and render as a plain Prospect.
        add_column_if_missing(&conn, "utterances", "remote_label", "INTEGER")?;
        // Practice sessions (spoken AI roleplay). is_practice segments
        // every downstream consumer (analytics, report routing);
        // practice_json snapshots the persona {id, label, role, voice}
        // for the review header + report participants. Inert columns
        // when the practice flag is off.
        add_column_if_missing(
            &conn,
            "sessions",
            "is_practice",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        add_column_if_missing(&conn, "sessions", "practice_json", "TEXT")?;
        // Normalized counterpart-company key (usually an email domain, or a
        // user-typed company string). Drives cross-call context: prior calls
        // with the same key feed a "previous calls with this company" block
        // into the live coach prompts. Nullable — sessions without a known
        // counterpart never match anything.
        add_column_if_missing(&conn, "sessions", "counterpart_domain", "TEXT")?;
        // Deterministic behavioral vector (practice::prosody), computed
        // at practice-session stop for BOTH A/B arms — the primary
        // outcome record.
        add_column_if_missing(&conn, "sessions", "practice_metrics_json", "TEXT")?;
        // Distinct from a null company_domain (which means "derive it from
        // the attendees"): this is the founder explicitly switching
        // cross-call memory off for one event.
        add_column_if_missing(
            &conn,
            "event_prep",
            "counterpart_disabled",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        Ok(())
    }

    pub fn create_session(
        &self,
        id: &str,
        started_at: &str,
        title: &str,
        call_plan: Option<&[String]>,
        planned_duration_sec: Option<i64>,
        mode: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let plan_json = call_plan
            .filter(|items| !items.is_empty())
            .map(|items| serde_json::to_string(items))
            .transpose()
            .context("serializing call plan")?;
        conn.execute(
            "INSERT INTO sessions
                (id, started_at, title, call_plan_json, planned_duration_sec, mode)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![id, started_at, title, plan_json, planned_duration_sec, mode],
        )?;
        Ok(())
    }

    /// Create a practice (spoken AI roleplay) session row. Practice
    /// sessions never carry a call plan or planned duration; they DO
    /// snapshot the persona so the review header and the report's
    /// participants survive persona edits.
    pub fn create_practice_session(
        &self,
        id: &str,
        started_at: &str,
        title: &str,
        mode: &str,
        practice_json: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO sessions (id, started_at, title, mode, is_practice, practice_json)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)",
            rusqlite::params![id, started_at, title, mode, practice_json],
        )?;
        Ok(())
    }

    pub fn set_practice_metrics(&self, id: &str, metrics_json: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE sessions SET practice_metrics_json = ?2 WHERE id = ?1",
            rusqlite::params![id, metrics_json],
        )?;
        Ok(())
    }

    pub fn finish_session(
        &self,
        id: &str,
        ended_at: &str,
        duration_sec: i64,
        end_reason: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        // Update nudge_count from actual nudge rows, then set status
        conn.execute(
            "UPDATE sessions SET
                status = 'complete',
                ended_at = ?2,
                duration_sec = ?3,
                end_reason = ?4,
                nudge_count = (SELECT COUNT(*) FROM nudges WHERE session_id = ?1 AND suppressed IS NULL)
            WHERE id = ?1",
            rusqlite::params![id, ended_at, duration_sec, end_reason],
        )?;
        Ok(())
    }

    /// Metadata used by the resume path to decide eligibility. Returns
    /// `None` when the session id doesn't exist so the caller can surface a
    /// clean "not found" rather than a fault. `mode` falls back to the
    /// discovery default for legacy rows with a NULL mode column.
    pub fn session_end_meta(&self, id: &str) -> Result<Option<SessionEndMeta>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let meta = conn
            .query_row(
                "SELECT status, ended_at, started_at, mode, duration_sec, is_practice
                 FROM sessions WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok(SessionEndMeta {
                        status: row.get(0)?,
                        ended_at: row.get(1)?,
                        started_at: row.get(2)?,
                        mode: row
                            .get::<_, Option<String>>(3)?
                            .unwrap_or_else(|| "discovery".to_string()),
                        duration_sec: row.get(4)?,
                        is_practice: row.get::<_, i64>(5)? != 0,
                    })
                },
            )
            .optional()?;
        Ok(meta)
    }

    /// Revert an ended (or orphaned) session back to the `recording` state so
    /// the audio + coach pipeline can re-attach to the same row and append to
    /// the same transcript. Clears `ended_at`; leaves `duration_sec` and the
    /// prior audit untouched (a later `finish_session` overwrites the former,
    /// and a fresh audit naturally supersedes the latter by created_at).
    pub fn reopen_session(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE sessions SET status = 'recording', ended_at = NULL WHERE id = ?1",
            rusqlite::params![id],
        )?;
        Ok(())
    }

    /// All rows still `status = 'recording'`. On a fresh launch the
    /// in-memory session map is always empty, so every row this returns is
    /// a candidate orphan — the caller (an app-level command, not the
    /// store) is responsible for filtering out ids that *are* live when
    /// this is called mid-session for any other reason.
    pub fn list_recording_sessions(&self) -> Result<Vec<RecordingSessionRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, title, started_at, is_practice FROM sessions WHERE status = 'recording' ORDER BY started_at DESC",
        )?;
        let rows: Vec<RecordingSessionRow> = stmt
            .query_map([], |row| {
                Ok(RecordingSessionRow {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    started_at: row.get(2)?,
                    is_practice: row.get::<_, i64>(3)? != 0,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Cheap counts used for the session_ended telemetry event. Numeric
    /// only — never reads nudge or card text.
    pub fn session_telemetry_counts(&self, id: &str) -> Result<SessionTelemetryCounts> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let nudge_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM nudges WHERE session_id = ?1 AND suppressed IS NULL",
            rusqlite::params![id],
            |row| row.get(0),
        )?;
        // NOTE: this counts GUIDANCE-CARD dismissals (guidance_cards.dismissed),
        // not nudge dismissals — the telemetry key `dismissed_count` predates
        // nudge dismiss and dashboards depend on that meaning.
        let dismissed_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM guidance_cards WHERE session_id = ?1 AND dismissed = 1",
            rusqlite::params![id],
            |row| row.get(0),
        )?;
        let nudge_dismissed_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM nudges WHERE session_id = ?1 AND dismissed = 1",
            rusqlite::params![id],
            |row| row.get(0),
        )?;
        let nudge_expanded_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM nudges WHERE session_id = ?1 AND expanded = 1",
            rusqlite::params![id],
            |row| row.get(0),
        )?;
        Ok(SessionTelemetryCounts {
            nudge_count: nudge_count.max(0) as u32,
            dismissed_count: dismissed_count.max(0) as u32,
            nudge_dismissed_count: nudge_dismissed_count.max(0) as u32,
            nudge_expanded_count: nudge_expanded_count.max(0) as u32,
        })
    }

    pub fn is_practice_session(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let v: i64 = conn.query_row(
            "SELECT is_practice FROM sessions WHERE id = ?1",
            rusqlite::params![id],
            |row| row.get(0),
        )?;
        Ok(v != 0)
    }

    pub fn get_session_mode(&self, id: &str) -> Result<String> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mode: String = conn.query_row(
            "SELECT mode FROM sessions WHERE id = ?1",
            rusqlite::params![id],
            |row| row.get(0),
        )?;
        Ok(mode)
    }

    pub fn set_session_mode(&self, id: &str, mode: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE sessions SET mode = ?2 WHERE id = ?1",
            rusqlite::params![id, mode],
        )?;
        Ok(())
    }

    /// `None` when the session id doesn't exist (unlike `get_session_mode`,
    /// which errors) — used by `get_active_session` where a missing row
    /// just means "fall back to the discovery default" rather than a fault.
    pub fn session_mode(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let result = conn
            .query_row(
                "SELECT mode FROM sessions WHERE id = ?1",
                rusqlite::params![id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(result)
    }

    /// Atomic check-and-set on the session mode: writes `mode` only when
    /// the stored mode still equals `expected`. Returns whether the write
    /// applied. Used by the live coach selector so a concurrent explicit
    /// user relabel (`switch_session_mode`) can never be clobbered by the
    /// selector's check-then-write window.
    pub fn set_session_mode_if_current(
        &self,
        id: &str,
        expected: &str,
        mode: &str,
    ) -> Result<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let rows = conn.execute(
            "UPDATE sessions SET mode = ?3 WHERE id = ?1 AND mode = ?2",
            rusqlite::params![id, expected, mode],
        )?;
        Ok(rows > 0)
    }

    /// Persist the live-generated coach's identity: display label + the
    /// compiled rulebook JSON the post-call "Save this coach" affordance
    /// consumes. Written once at swap time.
    pub fn set_auto_coach(&self, id: &str, label: &str, json: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE sessions SET auto_coach_label = ?2, auto_coach_json = ?3 WHERE id = ?1",
            rusqlite::params![id, label, json],
        )?;
        Ok(())
    }

    /// Null the saved-coach rulebook after a successful "Save this coach"
    /// so the affordance disappears (the label stays for display).
    pub fn clear_session_auto_coach(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE sessions SET auto_coach_json = NULL WHERE id = ?1",
            rusqlite::params![id],
        )?;
        Ok(())
    }

    /// Drop the live state-loop checkpoint. Used when a generated-coach
    /// swap kills the General state loop mid-call: the frozen open-loops
    /// snapshot would otherwise be presented by the post-call flex report
    /// as session-spanning fact — honest absence beats a stale assertion.
    pub fn clear_session_state_json(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE sessions SET session_state_json = NULL WHERE id = ?1",
            rusqlite::params![id],
        )?;
        Ok(())
    }

    /// Persist the per-session coach suppression-drop counts (serialized
    /// `coach::counters::CoachDropSnapshot`), written once at session stop.
    pub fn set_coach_drop_counts(&self, id: &str, counts_json: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE sessions SET coach_drop_counts_json = ?2 WHERE id = ?1",
            rusqlite::params![id, counts_json],
        )?;
        Ok(())
    }

    pub fn set_session_state_json(&self, id: &str, state_json: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE sessions SET session_state_json = ?2 WHERE id = ?1",
            rusqlite::params![id, state_json],
        )?;
        Ok(())
    }

    /// The live state-loop checkpoint for a session, if any. The column
    /// holds a different JSON shape per mode (sales/fundraising/general
    /// state loops all write it) — callers must gate parsing on the
    /// session's mode. Used by the post-call flex report to feed the
    /// General open-loops tracker in as ground truth. `None` when the
    /// column is unset (e.g. a Discovery-mode session) or the row is absent.
    pub fn get_session_state_json(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let json = conn
            .query_row(
                "SELECT session_state_json FROM sessions WHERE id = ?1",
                rusqlite::params![id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(json)
    }

    pub fn insert_utterance(
        &self,
        session_id: &str,
        speaker: &str,
        text: &str,
        t_start: f64,
        t_end: f64,
        remote_label: Option<u8>,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO utterances (session_id, speaker, text, t_start, t_end, remote_label) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![session_id, speaker, text, t_start, t_end, remote_label],
        )?;
        Ok(())
    }

    /// Returns the inserted row id so the emit path can carry it to the
    /// frontend (dismiss/expand need it). `created_at` is stamped here in
    /// the same RFC3339 convention as `guidance_cards.created_at`, giving
    /// true delivery-time measurement against the transcript's `t_anchor`.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_nudge(
        &self,
        session_id: &str,
        emoji: &str,
        label: &str,
        text: &str,
        severity: &str,
        rule: &str,
        evidence_quote: &str,
        t_anchor: f64,
        nudge_type: Option<&str>,
        suppressed: Option<&str>,
    ) -> Result<i64> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let created_at = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO nudges (session_id, emoji, label, text, severity, rule, evidence_quote, t_anchor, created_at, nudge_type, suppressed) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            rusqlite::params![session_id, emoji, label, text, severity, rule, evidence_quote, t_anchor, created_at, nudge_type, suppressed],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn dismiss_nudge(&self, nudge_id: i64) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let rows = conn.execute(
            "UPDATE nudges SET dismissed = 1 WHERE id = ?1",
            rusqlite::params![nudge_id],
        )?;
        if rows == 0 {
            anyhow::bail!("nudge {nudge_id} not found");
        }
        Ok(())
    }

    pub fn mark_nudge_expanded(&self, nudge_id: i64) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let rows = conn.execute(
            "UPDATE nudges SET expanded = 1 WHERE id = ?1",
            rusqlite::params![nudge_id],
        )?;
        if rows == 0 {
            anyhow::bail!("nudge {nudge_id} not found");
        }
        Ok(())
    }

    pub fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        // Subqueries compute critical_flag_count, top_flag, and
        // latest audit_json per session. We parse the audit JSON in
        // Rust (below) to derive a composite discovery score — keeping
        // the SQL simple and letting the dashboard UI key off a
        // single number per session without another round-trip.
        // The flag subqueries mean VIOLATIONS, not interrupts (approved
        // 2026-07-22): post-Track-A severity is the render TIER, so a
        // typed row (nudge_type present) counts as a flag unless it's a
        // positive/assist rule (proactive digs, converter asks); legacy
        // rows (nudge_type NULL) keep the old severity='critical'
        // meaning. Groups by LOWER(TRIM(rule)) so freeform rule
        // spellings collapse to one bucket.
        const IS_FLAG: &str = "(n.suppressed IS NULL \
                AND ((n.nudge_type IS NOT NULL AND LOWER(TRIM(n.rule)) != 'proactive' AND n.rule != 'CONVERT-01') \
                OR (n.nudge_type IS NULL AND n.severity = 'critical')))";
        let sql = format!(
            "SELECT
                s.id, s.title, s.started_at, s.ended_at, s.duration_sec, s.status, s.mode, s.nudge_count,
                (SELECT COUNT(*) FROM nudges n
                    WHERE n.session_id = s.id AND {IS_FLAG}) AS critical_flag_count,
                (SELECT LOWER(TRIM(rule)) FROM nudges n
                    WHERE n.session_id = s.id AND {IS_FLAG}
                    GROUP BY LOWER(TRIM(rule))
                    ORDER BY COUNT(*) DESC
                    LIMIT 1) AS top_flag,
                (SELECT audit_json FROM audits a
                    WHERE a.session_id = s.id
                    ORDER BY a.created_at DESC
                    LIMIT 1) AS audit_json,
                s.auto_coach_label, s.is_practice
             FROM sessions s WHERE s.status != 'planned' ORDER BY s.started_at DESC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            let audit_json: Option<String> = row.get(10)?;
            let composite_score = audit_json.as_deref().and_then(composite_from_audit_json);
            Ok(SessionSummary {
                id: row.get(0)?,
                title: row.get(1)?,
                started_at: row.get(2)?,
                ended_at: row.get(3)?,
                duration_sec: row.get(4)?,
                status: row.get(5)?,
                mode: row.get(6)?,
                nudge_count: row.get(7)?,
                critical_flag_count: row.get(8)?,
                top_flag: row.get(9)?,
                composite_score,
                auto_coach_label: row.get(11)?,
                is_practice: row.get::<_, i64>(12)? != 0,
            })
        })?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row?);
        }
        Ok(sessions)
    }

    pub fn get_session_with_data(&self, id: &str) -> Result<SessionDetail> {
        let conn = self.conn.lock().expect("store mutex poisoned");

        let session = conn.query_row(
            "SELECT
                s.id, s.title, s.started_at, s.ended_at, s.duration_sec, s.status, s.mode, s.nudge_count,
                (SELECT COUNT(*) FROM nudges n
                    WHERE n.session_id = s.id AND n.severity = 'critical') AS critical_flag_count,
                (SELECT LOWER(TRIM(rule)) FROM nudges n
                    WHERE n.session_id = s.id AND n.severity = 'critical'
                    GROUP BY LOWER(TRIM(rule))
                    ORDER BY COUNT(*) DESC
                    LIMIT 1) AS top_flag,
                (SELECT audit_json FROM audits a
                    WHERE a.session_id = s.id
                    ORDER BY a.created_at DESC
                    LIMIT 1) AS audit_json,
                s.auto_coach_label, s.auto_coach_json, s.is_practice, s.practice_json
             FROM sessions s WHERE s.id = ?1",
            rusqlite::params![id],
            |row| {
                let audit_json: Option<String> = row.get(10)?;
                let composite_score = audit_json
                    .as_deref()
                    .and_then(composite_from_audit_json);
                let auto_coach_json: Option<String> = row.get(12)?;
                let practice_json: Option<String> = row.get(14)?;
                Ok((
                    SessionSummary {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        started_at: row.get(2)?,
                        ended_at: row.get(3)?,
                        duration_sec: row.get(4)?,
                        status: row.get(5)?,
                        mode: row.get(6)?,
                        nudge_count: row.get(7)?,
                        critical_flag_count: row.get(8)?,
                        top_flag: row.get(9)?,
                        composite_score,
                        auto_coach_label: row.get(11)?,
                        is_practice: row.get::<_, i64>(13)? != 0,
                    },
                    auto_coach_json,
                    practice_json,
                ))
            },
        )?;
        let (session, auto_coach_json, practice_json) = session;

        let mut u_stmt = conn.prepare(
            "SELECT id, speaker, text, t_start, t_end, is_final, remote_label
             FROM utterances WHERE session_id = ?1 ORDER BY t_start ASC",
        )?;
        let utterances: Vec<UtteranceRow> = u_stmt
            .query_map(rusqlite::params![id], |row| {
                Ok(UtteranceRow {
                    id: row.get(0)?,
                    speaker: row.get(1)?,
                    text: row.get(2)?,
                    t_start: row.get(3)?,
                    t_end: row.get(4)?,
                    is_final: row.get::<_, i32>(5)? != 0,
                    remote_label: row.get::<_, Option<u8>>(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut n_stmt = conn.prepare(
            "SELECT id, emoji, label, text, severity, rule, evidence_quote, t_anchor, nudge_type, suppressed, wanted_live
             FROM nudges WHERE session_id = ?1 ORDER BY t_anchor ASC",
        )?;
        let nudges: Vec<NudgeRow> = n_stmt
            .query_map(rusqlite::params![id], |row| {
                Ok(NudgeRow {
                    id: row.get(0)?,
                    emoji: row.get(1)?,
                    label: row.get(2)?,
                    text: row.get(3)?,
                    severity: row.get(4)?,
                    rule: row.get(5)?,
                    evidence_quote: row.get(6)?,
                    t_anchor: row.get(7)?,
                    nudge_type: row.get(8)?,
                    suppressed: row.get(9)?,
                    wanted_live: row.get::<_, i32>(10)? != 0,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut g_stmt = conn.prepare(
            "SELECT id, kind, emoji, text, evidence_quote, t_anchor, created_at, dismissed, priority, suppressed, wanted_live, label
             FROM guidance_cards WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let guidance: Vec<GuidanceCardRow> = g_stmt
            .query_map(rusqlite::params![id], |row| {
                Ok(GuidanceCardRow {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    priority: row.get(8)?,
                    emoji: row.get(2)?,
                    text: row.get(3)?,
                    evidence_quote: row.get(4)?,
                    t_anchor: row.get(5)?,
                    created_at: row.get(6)?,
                    dismissed: row.get::<_, i32>(7)? != 0,
                    suppressed: row.get(9)?,
                    wanted_live: row.get::<_, i32>(10)? != 0,
                    label: row.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut a_stmt = conn.prepare(
            "SELECT id, question, answer, provider, model, created_at
             FROM session_asks WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let asks: Vec<SessionAskRow> = a_stmt
            .query_map(rusqlite::params![id], |row| {
                Ok(SessionAskRow {
                    id: row.get(0)?,
                    question: row.get(1)?,
                    answer: row.get(2)?,
                    provider: row.get(3)?,
                    model: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        let (call_plan, call_plan_covered, planned_duration_sec, prospect_context, call_context) = conn
            .query_row(
                "SELECT call_plan_json, call_plan_covered_json, planned_duration_sec, prospect_context, call_context FROM sessions WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?
            .map(|(plan_json, covered_json, duration, prospect_ctx, call_ctx)| {
                let plan = plan_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
                    .unwrap_or_default();
                let covered = covered_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Vec<bool>>(raw).ok())
                    .unwrap_or_default();
                (plan, covered, duration, prospect_ctx, call_ctx)
            })
            .unwrap_or_default();

        let mut att_stmt = conn.prepare(
            "SELECT id, session_id, bucket, kind, name, mime_type, size_bytes, data_path, url, created_at, summary
             FROM session_attachments WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let all_attachments: Vec<AttachmentRow> = att_stmt
            .query_map(rusqlite::params![id], |row| {
                Ok(AttachmentRow {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    bucket: row.get(2)?,
                    kind: row.get(3)?,
                    name: row.get(4)?,
                    mime_type: row.get(5)?,
                    size_bytes: row.get(6)?,
                    data_path: row.get(7)?,
                    url: row.get(8)?,
                    created_at: row.get(9)?,
                    summary: row.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        Ok(SessionDetail {
            session,
            utterances,
            nudges,
            guidance,
            asks,
            call_plan,
            call_plan_covered,
            planned_duration_sec,
            prospect_context,
            call_context,
            attachments: all_attachments,
            auto_coach_json,
            practice_json,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_guidance_card(
        &self,
        session_id: &str,
        kind: &str,
        priority: &str,
        emoji: &str,
        label: &str,
        text: &str,
        evidence_quote: &str,
        t_anchor: f64,
        created_at: &str,
        suppressed: Option<&str>,
    ) -> Result<i64> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO guidance_cards
                (session_id, kind, priority, emoji, label, text, evidence_quote, t_anchor, created_at, suppressed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                session_id,
                kind,
                priority,
                emoji,
                label,
                text,
                evidence_quote,
                t_anchor,
                created_at,
                suppressed
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Flip the review-surface "I'd have wanted this live" flag on a
    /// suppressed nudge or guidance card — preference data for future
    /// suppression tuning.
    pub fn set_wanted_live(&self, kind: &str, id: i64, wanted: bool) -> Result<()> {
        let table = match kind {
            "nudge" => "nudges",
            "guidance" => "guidance_cards",
            other => anyhow::bail!("unknown wanted_live kind: {other}"),
        };
        let conn = self.conn.lock().expect("store mutex poisoned");
        let rows = conn.execute(
            &format!("UPDATE {table} SET wanted_live = ?1 WHERE id = ?2"),
            rusqlite::params![wanted as i64, id],
        )?;
        if rows == 0 {
            anyhow::bail!("{kind} {id} not found");
        }
        Ok(())
    }

    pub fn list_guidance_cards(
        &self,
        session_id: &str,
        include_dismissed: bool,
    ) -> Result<Vec<GuidanceCardRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        // Live cards only — suppressed rows exist for the review surface,
        // never for the in-call panel.
        let sql = if include_dismissed {
            "SELECT id, kind, emoji, text, evidence_quote, t_anchor, created_at, dismissed, priority, suppressed, wanted_live, label
             FROM guidance_cards WHERE session_id = ?1 AND suppressed IS NULL ORDER BY id ASC"
        } else {
            "SELECT id, kind, emoji, text, evidence_quote, t_anchor, created_at, dismissed, priority, suppressed, wanted_live, label
             FROM guidance_cards WHERE session_id = ?1 AND dismissed = 0 AND suppressed IS NULL ORDER BY id ASC"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows: Vec<GuidanceCardRow> = stmt
            .query_map(rusqlite::params![session_id], |row| {
                Ok(GuidanceCardRow {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    priority: row.get(8)?,
                    emoji: row.get(2)?,
                    text: row.get(3)?,
                    evidence_quote: row.get(4)?,
                    t_anchor: row.get(5)?,
                    created_at: row.get(6)?,
                    dismissed: row.get::<_, i32>(7)? != 0,
                    suppressed: row.get(9)?,
                    wanted_live: row.get::<_, i32>(10)? != 0,
                    label: row.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn list_utterances(&self, session_id: &str) -> Result<Vec<UtteranceRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, speaker, text, t_start, t_end, is_final, remote_label
             FROM utterances WHERE session_id = ?1 ORDER BY t_start ASC",
        )?;
        let rows: Vec<UtteranceRow> = stmt
            .query_map(rusqlite::params![session_id], |row| {
                Ok(UtteranceRow {
                    id: row.get(0)?,
                    speaker: row.get(1)?,
                    text: row.get(2)?,
                    t_start: row.get(3)?,
                    t_end: row.get(4)?,
                    is_final: row.get::<_, i32>(5)? != 0,
                    remote_label: row.get::<_, Option<u8>>(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn insert_session_ask(
        &self,
        session_id: &str,
        question: &str,
        answer: &str,
        provider: &str,
        model: &str,
        created_at: &str,
    ) -> Result<i64> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO session_asks
                (session_id, question, answer, provider, model, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![session_id, question, answer, provider, model, created_at],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_session_asks(&self, session_id: &str) -> Result<Vec<SessionAskRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, question, answer, provider, model, created_at
             FROM session_asks WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let rows: Vec<SessionAskRow> = stmt
            .query_map(rusqlite::params![session_id], |row| {
                Ok(SessionAskRow {
                    id: row.get(0)?,
                    question: row.get(1)?,
                    answer: row.get(2)?,
                    provider: row.get(3)?,
                    model: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn dismiss_guidance_card(&self, card_id: i64) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let rows = conn.execute(
            "UPDATE guidance_cards SET dismissed = 1 WHERE id = ?1",
            rusqlite::params![card_id],
        )?;
        if rows == 0 {
            anyhow::bail!("guidance card {card_id} not found");
        }
        Ok(())
    }

    pub fn update_session_title(&self, id: &str, title: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let rows = conn.execute(
            "UPDATE sessions SET title = ?2 WHERE id = ?1",
            rusqlite::params![id, title],
        )?;
        if rows == 0 {
            anyhow::bail!("session {id} not found");
        }
        Ok(())
    }

    pub fn delete_session(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute("DELETE FROM sessions WHERE id = ?1", rusqlite::params![id])?;
        Ok(())
    }

    pub fn delete_all_sessions(&self) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute("DELETE FROM sessions", [])?;
        Ok(())
    }

    pub fn create_planned_session(
        &self,
        id: &str,
        created_at: &str,
        title: &str,
        call_plan: Option<&[String]>,
        planned_duration_sec: Option<i64>,
        prospect_context: Option<&str>,
        call_context: Option<&str>,
        mode: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let plan_json = call_plan
            .filter(|items| !items.is_empty())
            .map(|items| serde_json::to_string(items))
            .transpose()
            .context("serializing call plan")?;
        conn.execute(
            "INSERT INTO sessions
                (id, started_at, title, status, call_plan_json, planned_duration_sec, prospect_context, call_context, mode)
             VALUES (?1, ?2, ?3, 'planned', ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![id, created_at, title, plan_json, planned_duration_sec, prospect_context, call_context, mode],
        )?;
        Ok(())
    }

    pub fn update_planned_session(
        &self,
        id: &str,
        title: &str,
        call_plan: Option<&[String]>,
        planned_duration_sec: Option<i64>,
        prospect_context: Option<&str>,
        call_context: Option<&str>,
        mode: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let plan_json = call_plan
            .filter(|items| !items.is_empty())
            .map(|items| serde_json::to_string(items))
            .transpose()
            .context("serializing call plan")?;
        let rows = conn.execute(
            "UPDATE sessions SET
                title = ?2,
                call_plan_json = ?3,
                planned_duration_sec = ?4,
                prospect_context = ?5,
                call_context = ?6,
                mode = ?7
             WHERE id = ?1 AND status = 'planned'",
            rusqlite::params![
                id,
                title,
                plan_json,
                planned_duration_sec,
                prospect_context,
                call_context,
                mode
            ],
        )?;
        if rows == 0 {
            anyhow::bail!("planned session {id} not found or already started");
        }
        Ok(())
    }

    pub fn list_planned_sessions(&self) -> Result<Vec<PlannedSessionSummary>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, title, started_at, mode, call_plan_json, planned_duration_sec, prospect_context, call_context
             FROM sessions WHERE status = 'planned' ORDER BY started_at ASC",
        )?;
        let rows: Vec<PlannedSessionSummary> = stmt
            .query_map([], |row| {
                let plan_json: Option<String> = row.get(4)?;
                let call_plan = plan_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                    .unwrap_or_default();
                Ok(PlannedSessionSummary {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    created_at: row.get(2)?,
                    mode: row.get(3)?,
                    call_plan,
                    planned_duration_sec: row.get(5)?,
                    prospect_context: row.get(6)?,
                    call_context: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Transition a planned session to 'recording' status, updating
    /// started_at to the actual recording start time. Returns the
    /// call_plan, planned_duration_sec, and prospect_context so the
    /// caller can seed the audio pipeline without a second query.
    pub fn transition_planned_to_recording(
        &self,
        id: &str,
        started_at: &str,
    ) -> Result<(Vec<String>, Option<i64>, Option<String>)> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let rows = conn.execute(
            "UPDATE sessions SET status = 'recording', started_at = ?2
             WHERE id = ?1 AND status = 'planned'",
            rusqlite::params![id, started_at],
        )?;
        if rows == 0 {
            anyhow::bail!("planned session {id} not found or not in planned status");
        }
        let (plan_json, duration, prospect_ctx) = conn.query_row(
            "SELECT call_plan_json, planned_duration_sec, prospect_context
             FROM sessions WHERE id = ?1",
            rusqlite::params![id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )?;
        let plan = plan_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
            .unwrap_or_default();
        Ok((plan, duration, prospect_ctx))
    }

    pub fn insert_audit(&self, session_id: &str, audit_json: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let id = format!("aud_{}", uuid::Uuid::new_v4());
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO audits (id, session_id, created_at, audit_json) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, session_id, now, audit_json],
        )?;
        Ok(())
    }

    pub fn get_audit(&self, session_id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT audit_json FROM audits WHERE session_id = ?1 ORDER BY created_at DESC LIMIT 1",
        )?;
        let result = stmt
            .query_row(rusqlite::params![session_id], |row| row.get::<_, String>(0))
            .optional()?;
        Ok(result)
    }

    pub fn create_attachment(
        &self,
        session_id: &str,
        kind: &str,
        name: &str,
        mime_type: &str,
        size_bytes: i64,
        data_path: Option<&str>,
        url: Option<&str>,
        created_at: &str,
    ) -> Result<i64> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO session_attachments
                (session_id, bucket, kind, name, mime_type, size_bytes, data_path, url, created_at)
             VALUES (?1, '', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                session_id, kind, name, mime_type, size_bytes, data_path, url, created_at
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_attachments(&self, session_id: &str) -> Result<Vec<AttachmentRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, session_id, bucket, kind, name, mime_type, size_bytes, data_path, url, created_at, summary
             FROM session_attachments WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let rows: Vec<AttachmentRow> = stmt
            .query_map(rusqlite::params![session_id], |row| {
                Ok(AttachmentRow {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    bucket: row.get(2)?,
                    kind: row.get(3)?,
                    name: row.get(4)?,
                    mime_type: row.get(5)?,
                    size_bytes: row.get(6)?,
                    data_path: row.get(7)?,
                    url: row.get(8)?,
                    created_at: row.get(9)?,
                    summary: row.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn get_attachment(&self, id: i64) -> Result<AttachmentRow> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT id, session_id, bucket, kind, name, mime_type, size_bytes, data_path, url, created_at, summary
             FROM session_attachments WHERE id = ?1",
            rusqlite::params![id],
            |row| {
                Ok(AttachmentRow {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    bucket: row.get(2)?,
                    kind: row.get(3)?,
                    name: row.get(4)?,
                    mime_type: row.get(5)?,
                    size_bytes: row.get(6)?,
                    data_path: row.get(7)?,
                    url: row.get(8)?,
                    created_at: row.get(9)?,
                    summary: row.get(10)?,
                })
            },
        )
        .map_err(|e| anyhow::anyhow!("attachment {id} not found: {e}"))
    }

    /// Store the extracted page content for a `url` attachment. Called from
    /// the detached ingestion task, so the row may have been deleted by the
    /// time it lands — a zero-row update is expected, not an error.
    pub fn set_attachment_summary(&self, id: i64, summary: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE session_attachments SET summary = ?2 WHERE id = ?1",
            rusqlite::params![id, summary],
        )?;
        Ok(())
    }

    pub fn delete_attachment(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let rows = conn.execute(
            "DELETE FROM session_attachments WHERE id = ?1",
            rusqlite::params![id],
        )?;
        if rows == 0 {
            anyhow::bail!("attachment {id} not found");
        }
        Ok(())
    }

    /// Replace the live agenda for a session: updates both the ordered question
    /// texts and the parallel covered-state array. Works on any session status
    /// so mid-call edits from the AgendaPanel go through the same path.
    pub fn update_session_agenda(
        &self,
        session_id: &str,
        questions: &[String],
        covered: &[bool],
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let plan_json = serde_json::to_string(questions).context("serializing agenda questions")?;
        let covered_json = serde_json::to_string(covered).context("serializing covered array")?;
        conn.execute(
            "UPDATE sessions SET call_plan_json = ?2, call_plan_covered_json = ?3 WHERE id = ?1",
            rusqlite::params![session_id, plan_json, covered_json],
        )?;
        Ok(())
    }

    /// The founder's agenda and its per-item covered flags. Narrow read for
    /// the Ask surface, which needs the plan without paying for the whole
    /// `get_session_with_data` load (it fetches utterances separately).
    /// Covered flags may be shorter than the plan on legacy rows — callers
    /// zip defensively.
    pub fn get_call_plan(&self, session_id: &str) -> Result<(Vec<String>, Vec<bool>)> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let row = conn
            .query_row(
                "SELECT call_plan_json, call_plan_covered_json FROM sessions WHERE id = ?1",
                rusqlite::params![session_id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()?;
        let Some((plan_json, covered_json)) = row else {
            return Ok((Vec::new(), Vec::new()));
        };
        let plan = plan_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
            .unwrap_or_default();
        let covered = covered_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<bool>>(s).ok())
            .unwrap_or_default();
        Ok((plan, covered))
    }

    /// The pre-call context summary generated at session start. Read back by
    /// the Ask surface so a question gets the same standing context the live
    /// coach had — the summary is already persisted, so this costs one row
    /// read rather than a second summarization pass.
    pub fn get_live_context_summary(&self, session_id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let v = conn
            .query_row(
                "SELECT live_context_summary FROM sessions WHERE id = ?1",
                rusqlite::params![session_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
    }

    pub fn set_live_context_summary(&self, session_id: &str, summary: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE sessions SET live_context_summary = ?2 WHERE id = ?1",
            rusqlite::params![session_id, summary],
        )?;
        Ok(())
    }

    /// Attach quick-start pre-call context to a just-created session row.
    /// Kept separate from `create_session` so its many call sites stay
    /// untouched; runs before `run_live_recording`'s summarization reads
    /// the row, so the notes flow into the live context summary.
    /// Merge pre-call context onto a session row without discarding what is
    /// already there. A planned session arrives carrying the `call_context`
    /// typed on the Plan page; notes that show up later (from an upcoming
    /// event's saved prep, or the mode picker's field) are APPENDED under
    /// their own label rather than replacing it. `coach::context` feeds the
    /// summarizer labelled sections, so both halves land in the one
    /// `## Session context` block the coach prompts carry — there is no
    /// winner to pick. `counterpart_domain` fills only when empty, so a key
    /// already on the row outranks a calendar-derived guess.
    ///
    /// On a fresh session (both columns NULL) this is a plain set.
    pub fn merge_precall_context(
        &self,
        session_id: &str,
        call_context: Option<&str>,
        counterpart_domain: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let existing: Option<String> = conn
            .query_row(
                "SELECT call_context FROM sessions WHERE id = ?1",
                rusqlite::params![session_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        let merged = merge_call_context(existing.as_deref(), call_context);
        conn.execute(
            "UPDATE sessions SET
                call_context = COALESCE(?2, call_context),
                counterpart_domain = COALESCE(counterpart_domain, ?3)
             WHERE id = ?1",
            rusqlite::params![session_id, merged, counterpart_domain],
        )?;
        Ok(())
    }

    pub fn session_counterpart_domain(&self, session_id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let domain = conn
            .query_row(
                "SELECT counterpart_domain FROM sessions WHERE id = ?1",
                rusqlite::params![session_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?;
        Ok(domain.flatten())
    }

    /// Upsert pre-call notes for an upcoming calendar event. Both fields
    /// empty deletes the row (the user cleared their notes). Every write
    /// also prunes rows untouched for 30 days — event ids are single-use,
    /// so stale rows only accumulate otherwise.
    pub fn upsert_event_prep(
        &self,
        event_id: &str,
        notes: Option<&str>,
        company_domain: Option<&str>,
        counterpart_disabled: bool,
        updated_at: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let notes = notes.map(str::trim).filter(|s| !s.is_empty());
        let domain = company_domain.map(str::trim).filter(|s| !s.is_empty());
        if notes.is_none() && domain.is_none() && !counterpart_disabled {
            conn.execute(
                "DELETE FROM event_prep WHERE event_id = ?1",
                rusqlite::params![event_id],
            )?;
        } else {
            conn.execute(
                "INSERT INTO event_prep (event_id, notes, company_domain, counterpart_disabled, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(event_id) DO UPDATE SET
                    notes = excluded.notes,
                    company_domain = excluded.company_domain,
                    counterpart_disabled = excluded.counterpart_disabled,
                    updated_at = excluded.updated_at",
                rusqlite::params![event_id, notes, domain, counterpart_disabled, updated_at],
            )?;
        }
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(30)).to_rfc3339();
        conn.execute(
            "DELETE FROM event_prep WHERE updated_at < ?1",
            rusqlite::params![cutoff],
        )?;
        Ok(())
    }

    pub fn get_event_prep(&self, event_id: &str) -> Result<Option<EventPrepRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let row = conn
            .query_row(
                "SELECT event_id, notes, company_domain, counterpart_disabled, updated_at
                 FROM event_prep WHERE event_id = ?1",
                rusqlite::params![event_id],
                |row| {
                    Ok(EventPrepRow {
                        event_id: row.get(0)?,
                        notes: row.get(1)?,
                        company_domain: row.get(2)?,
                        counterpart_disabled: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn get_event_preps(&self, event_ids: &[String]) -> Result<Vec<EventPrepRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT event_id, notes, company_domain, counterpart_disabled, updated_at
             FROM event_prep WHERE event_id = ?1",
        )?;
        let mut out = Vec::new();
        for id in event_ids {
            let row = stmt
                .query_row(rusqlite::params![id], |row| {
                    Ok(EventPrepRow {
                        event_id: row.get(0)?,
                        notes: row.get(1)?,
                        company_domain: row.get(2)?,
                        counterpart_disabled: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                })
                .optional()?;
            if let Some(r) = row {
                out.push(r);
            }
        }
        Ok(out)
    }

    /// Prior completed non-practice calls whose counterpart key matches,
    /// most recent first, each carrying its latest audit JSON (if one was
    /// generated). Feeds the cross-call context block and the upcoming-call
    /// prep blurb.
    /// Completed, non-practice call counts per mode. The volume half of the
    /// trends page, and what decides which modes get a findings block.
    pub fn completed_calls_by_mode(&self) -> Result<Vec<(String, i64)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT mode, COUNT(*) FROM sessions
             WHERE status = 'complete' AND COALESCE(is_practice, 0) = 0
             GROUP BY mode ORDER BY COUNT(*) DESC",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Every (rule, session) pair for a mode's completed non-practice calls.
    /// Aggregation happens in Rust because the rule ids need normalising
    /// first — see `audit::trends::normalise_rule`. Suppressed nudges count:
    /// suppression governs whether it was shown live, not whether the
    /// behaviour happened, and the behaviour is the fact.
    /// Changes whenever a new report lands. Cheap stand-in for "is the
    /// trends page stale": the page is derived entirely from stored audits,
    /// so audit count plus the newest timestamp captures every input.
    pub fn trends_fingerprint(&self) -> Result<String> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let (n, latest): (i64, Option<String>) = conn.query_row(
            "SELECT COUNT(*), MAX(created_at) FROM audits",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(format!("{n}:{}", latest.unwrap_or_default()))
    }

    /// The cached page, if it was built from the current inputs.
    pub fn cached_trends(&self, fingerprint: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let v = conn
            .query_row(
                "SELECT report_json FROM trends_cache WHERE id = 1 AND fingerprint = ?1",
                rusqlite::params![fingerprint],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(v)
    }

    pub fn put_cached_trends(&self, fingerprint: &str, report_json: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO trends_cache (id, fingerprint, report_json, generated_at)
             VALUES (1, ?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET
                fingerprint = excluded.fingerprint,
                report_json = excluded.report_json,
                generated_at = excluded.generated_at",
            rusqlite::params![fingerprint, report_json, chrono::Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn rule_hits_for_mode(&self, mode: &str) -> Result<Vec<(String, String, String)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT n.rule, n.session_id, COALESCE(n.evidence_quote, '')
             FROM nudges n
             JOIN sessions s ON s.id = n.session_id
             WHERE s.mode = ?1
               AND s.status = 'complete'
               AND COALESCE(s.is_practice, 0) = 0
               AND n.rule IS NOT NULL AND TRIM(n.rule) != ''
             ORDER BY n.created_at DESC",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![mode], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Stored audit JSON for a mode's completed non-practice calls, newest
    /// first. Shape-agnostic on purpose: every audit variant nests its
    /// `highlights` under the same key, so the caller extracts rather than
    /// deserializing into one of five report types.
    pub fn audits_for_mode(&self, mode: &str, limit: usize) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT s.title, a.audit_json
             FROM audits a
             JOIN sessions s ON s.id = a.session_id
             WHERE s.mode = ?1
               AND s.status = 'complete'
               AND COALESCE(s.is_practice, 0) = 0
             ORDER BY a.created_at DESC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![mode, limit as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn recent_company_calls(
        &self,
        counterpart_domain: &str,
        exclude_session_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CompanyCallRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT s.id, s.title, s.started_at,
                    (SELECT a.audit_json FROM audits a
                     WHERE a.session_id = s.id
                     ORDER BY a.created_at DESC LIMIT 1)
             FROM sessions s
             WHERE s.counterpart_domain = ?1
               AND s.status = 'complete'
               AND s.is_practice = 0
               AND (?2 IS NULL OR s.id != ?2)
             ORDER BY s.started_at DESC
             LIMIT ?3",
        )?;
        let rows: Vec<CompanyCallRow> = stmt
            .query_map(
                rusqlite::params![counterpart_domain, exclude_session_id, limit as i64],
                |row| {
                    Ok(CompanyCallRow {
                        session_id: row.get(0)?,
                        title: row.get(1)?,
                        started_at: row.get(2)?,
                        audit_json: row.get(3)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn save_email_draft(&self, session_id: &str, draft_json: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE sessions SET last_email_draft = ?2 WHERE id = ?1",
            rusqlite::params![session_id, draft_json],
        )?;
        Ok(())
    }

    pub fn get_email_draft(&self, session_id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let result = conn
            .query_row(
                "SELECT last_email_draft FROM sessions WHERE id = ?1",
                rusqlite::params![session_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(result)
    }

    /// Count of persisted utterances for a session. Used by the audit to wait
    /// for the transcript to settle after Stop (the last utterances land a beat
    /// later on the Deepgram receiver) before snapshotting it.
    pub fn utterance_count(&self, session_id: &str) -> Result<i64> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM utterances WHERE session_id = ?1",
            rusqlite::params![session_id],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    pub fn count_attachments_by_kind(&self, session_id: &str, kind: &str) -> Result<i64> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM session_attachments WHERE session_id = ?1 AND kind = ?2",
            rusqlite::params![session_id, kind],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    /// Returns all data_paths (file attachments only) for a session, used to
    /// clean up files from disk when a session is deleted.
    pub fn list_attachment_paths(&self, session_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT data_path FROM session_attachments WHERE session_id = ?1 AND kind = 'file' AND data_path IS NOT NULL",
        )?;
        let paths: Vec<String> = stmt
            .query_map(rusqlite::params![session_id], |row| row.get(0))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_memory_store() -> Store {
        let store = Store::new(PathBuf::from(":memory:")).expect("open in-memory store");
        store.init_schema().expect("init schema");
        store
    }

    #[test]
    fn precall_context_and_company_history_roundtrip() {
        let store = in_memory_store();

        // Two prior completed calls with acme.com, one still recording, one
        // practice — only the completed non-practice rows should match.
        for (id, when) in [("old-1", "2026-07-01T00:00:00Z"), ("old-2", "2026-07-20T00:00:00Z")] {
            store
                .create_session(id, when, "Acme call", None, None, "discovery")
                .expect("create");
            store
                .merge_precall_context(id, Some("notes"), Some("acme.com"))
                .expect("set ctx");
            store
                .finish_session(id, when, 60, "user_stop")
                .expect("finish");
        }
        store
            .insert_audit(
                "old-2",
                r#"{"callSummary":{"headline":"They churn on onboarding.","keyTakeaways":["Lost 3 in June"],"nextSteps":[]}}"#,
            )
            .expect("audit");
        store
            .create_session("live-now", "2026-08-05T00:00:00Z", "Acme again", None, None, "discovery")
            .expect("create");
        store
            .merge_precall_context("live-now", None, Some("acme.com"))
            .expect("set ctx");

        assert_eq!(
            store.session_counterpart_domain("live-now").expect("get"),
            Some("acme.com".to_string())
        );
        let rows = store
            .recent_company_calls("acme.com", Some("live-now"), 3)
            .expect("query");
        assert_eq!(rows.len(), 2);
        // Most recent first, carrying its audit JSON.
        assert_eq!(rows[0].session_id, "old-2");
        assert!(rows[0].audit_json.as_deref().unwrap().contains("churn"));
        assert!(rows[1].audit_json.is_none());
    }

    #[test]
    fn merge_call_context_appends_without_losing_either_half() {
        // Fresh row: a plain set.
        assert_eq!(
            merge_call_context(None, Some("ask about churn")),
            Some("ask about churn".to_string())
        );
        // Nothing incoming: caller's COALESCE leaves the column alone.
        assert_eq!(merge_call_context(Some("plan notes"), None), None);
        assert_eq!(merge_call_context(Some("plan notes"), Some("   ")), None);
        // The case this exists for: a plan's own notes plus notes typed
        // against the meeting. Both survive, labelled.
        let merged = merge_call_context(Some("plan notes"), Some("they just raised"))
            .expect("merged");
        assert!(merged.contains("plan notes"));
        assert!(merged.contains("they just raised"));
        assert!(merged.contains(LATE_NOTES_LABEL));
        // Picker prefill round-trip — the same text must not double up.
        assert_eq!(merge_call_context(Some("plan notes"), Some("plan notes")), None);
    }

    #[test]
    fn merge_precall_context_keeps_the_rows_existing_company_key() {
        let store = in_memory_store();
        store
            .create_session("s1", "2026-08-07T00:00:00Z", "Acme", None, None, "discovery")
            .expect("create");
        store
            .merge_precall_context("s1", Some("from the plan"), Some("acme.com"))
            .expect("first");
        // A calendar-derived guess arriving later must not overwrite the key
        // already on the row, but its notes still get appended.
        store
            .merge_precall_context("s1", Some("from the event"), Some("other.com"))
            .expect("second");

        assert_eq!(
            store.session_counterpart_domain("s1").expect("get"),
            Some("acme.com".to_string())
        );
        let detail = store.get_session_with_data("s1").expect("detail");
        let ctx = detail.call_context.expect("call context");
        assert!(ctx.contains("from the plan"));
        assert!(ctx.contains("from the event"));
    }

    #[test]
    fn event_prep_upsert_get_and_clear() {
        let store = in_memory_store();
        let now = chrono::Utc::now().to_rfc3339();
        store
            .upsert_event_prep("ev-1", Some("ask about churn"), Some("acme.com"), false, &now)
            .expect("upsert");
        store
            .upsert_event_prep(
                "ev-1",
                Some("ask about churn AND pricing"),
                Some("acme.com"),
                false,
                &now,
            )
            .expect("update");

        let rows = store
            .get_event_preps(&["ev-1".to_string(), "ev-missing".to_string()])
            .expect("get");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].notes.as_deref(), Some("ask about churn AND pricing"));
        assert_eq!(rows[0].company_domain.as_deref(), Some("acme.com"));

        // Clearing both fields deletes the row.
        store
            .upsert_event_prep("ev-1", Some("  "), None, false, &now)
            .expect("clear");
        assert!(store.get_event_prep("ev-1").expect("get").is_none());
    }

    #[test]
    fn event_prep_keeps_a_disabled_only_row() {
        let store = in_memory_store();
        let now = chrono::Utc::now().to_rfc3339();
        store
            .upsert_event_prep("ev-1", None, None, true, &now)
            .expect("upsert");
        let row = store.get_event_prep("ev-1").expect("get").expect("present");
        assert!(row.counterpart_disabled);
        assert!(row.notes.is_none());
    }

    #[test]
    fn event_prep_still_deletes_a_fully_empty_row() {
        let store = in_memory_store();
        let now = chrono::Utc::now().to_rfc3339();
        store
            .upsert_event_prep("ev-1", Some("ask about churn"), None, false, &now)
            .expect("upsert");
        store
            .upsert_event_prep("ev-1", Some("  "), None, false, &now)
            .expect("clear");
        assert!(store.get_event_prep("ev-1").expect("get").is_none());
    }

    #[test]
    fn event_prep_defaults_to_enabled() {
        let store = in_memory_store();
        let now = chrono::Utc::now().to_rfc3339();
        store
            .upsert_event_prep("ev-1", Some("notes"), None, false, &now)
            .expect("upsert");
        let row = store.get_event_prep("ev-1").expect("get").expect("present");
        assert!(!row.counterpart_disabled);
    }

    #[test]
    fn finish_session_writes_end_reason() {
        let store = in_memory_store();
        store
            .create_session("sess-1", "2026-07-07T00:00:00Z", "Test call", None, None, "discovery")
            .expect("create session");

        store
            .finish_session("sess-1", "2026-07-07T00:42:00Z", 42, "auto_stop")
            .expect("finish session");

        let conn = store.conn.lock().expect("store mutex poisoned");
        let (status, end_reason): (String, Option<String>) = conn
            .query_row(
                "SELECT status, end_reason FROM sessions WHERE id = ?1",
                rusqlite::params!["sess-1"],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("query session");
        assert_eq!(status, "complete");
        assert_eq!(end_reason.as_deref(), Some("auto_stop"));
    }

    #[test]
    fn session_end_meta_reads_finished_session() {
        let store = in_memory_store();
        store
            .create_session("sess-2", "2026-07-07T00:00:00Z", "Test call", None, None, "sales")
            .expect("create session");
        store
            .finish_session("sess-2", "2026-07-07T00:42:00Z", 42, "user_stop")
            .expect("finish session");

        let meta = store
            .session_end_meta("sess-2")
            .expect("query meta")
            .expect("meta present");
        assert_eq!(meta.status, "complete");
        assert_eq!(meta.ended_at.as_deref(), Some("2026-07-07T00:42:00Z"));
        assert_eq!(meta.started_at, "2026-07-07T00:00:00Z");
        assert_eq!(meta.mode, "sales");
        assert_eq!(meta.duration_sec, 42);
        assert!(!meta.is_practice);
    }

    #[test]
    fn session_end_meta_flags_practice_sessions() {
        let store = in_memory_store();
        store
            .create_practice_session(
                "sess-practice",
                "2026-07-07T00:00:00Z",
                "Practice: Skeptical seed VC",
                "fundraising",
                "{}",
            )
            .expect("create practice session");
        store
            .finish_session("sess-practice", "2026-07-07T00:10:00Z", 600, "user_stop")
            .expect("finish session");

        let meta = store
            .session_end_meta("sess-practice")
            .expect("query meta")
            .expect("meta present");
        assert!(meta.is_practice);
    }

    #[test]
    fn session_end_meta_missing_is_none() {
        let store = in_memory_store();
        assert!(store.session_end_meta("nope").expect("query meta").is_none());
    }

    #[test]
    fn get_session_state_json_roundtrips() {
        let store = in_memory_store();
        store
            .create_session("sess-state", "2026-07-07T00:00:00Z", "Test call", None, None, "sales")
            .expect("create session");

        assert_eq!(
            store
                .get_session_state_json("sess-state")
                .expect("query state json"),
            None,
            "never-set state json should read back as None"
        );

        store
            .set_session_state_json("sess-state", "{\"budget_surfaced\":true}")
            .expect("set state json");

        assert_eq!(
            store
                .get_session_state_json("sess-state")
                .expect("query state json"),
            Some("{\"budget_surfaced\":true}".to_string())
        );
    }

    #[test]
    fn get_session_state_json_missing_session_is_none() {
        let store = in_memory_store();
        assert_eq!(
            store
                .get_session_state_json("nope")
                .expect("query state json"),
            None
        );
    }

    #[test]
    fn reopen_session_reverts_status_and_clears_ended_at() {
        let store = in_memory_store();
        store
            .create_session("sess-3", "2026-07-07T00:00:00Z", "Test call", None, None, "discovery")
            .expect("create session");
        store
            .finish_session("sess-3", "2026-07-07T00:42:00Z", 42, "user_stop")
            .expect("finish session");

        store.reopen_session("sess-3").expect("reopen session");

        let meta = store
            .session_end_meta("sess-3")
            .expect("query meta")
            .expect("meta present");
        assert_eq!(meta.status, "recording");
        assert_eq!(meta.ended_at, None);
        // duration_sec is preserved until the next finish_session overwrites it.
        assert_eq!(meta.duration_sec, 42);
    }

    #[test]
    fn list_recording_sessions_returns_only_recording_status() {
        let store = in_memory_store();
        store
            .create_session("sess-recording", "2026-07-07T00:00:00Z", "Still going", None, None, "discovery")
            .expect("create recording session");
        store
            .create_session("sess-complete", "2026-07-07T00:00:00Z", "Already done", None, None, "discovery")
            .expect("create complete session");
        store
            .finish_session("sess-complete", "2026-07-07T00:42:00Z", 42, "user_stop")
            .expect("finish session");

        let recording = store
            .list_recording_sessions()
            .expect("list recording sessions");

        assert_eq!(recording.len(), 1);
        assert_eq!(recording[0].id, "sess-recording");
        assert_eq!(recording[0].title, "Still going");
        assert_eq!(recording[0].started_at, "2026-07-07T00:00:00Z");
        assert!(!recording[0].is_practice);
    }

    #[test]
    fn list_recording_sessions_flags_practice_rows() {
        let store = in_memory_store();
        store
            .create_practice_session(
                "sess-practice-orphan",
                "2026-07-07T00:00:00Z",
                "Practice: Skeptical seed VC",
                "fundraising",
                "{}",
            )
            .expect("create practice session");

        let recording = store
            .list_recording_sessions()
            .expect("list recording sessions");
        assert_eq!(recording.len(), 1);
        assert!(recording[0].is_practice);
    }

    /// Fresh install: the base CREATE TABLE alone (plus idempotent
    /// migrations) must give insert_nudge everything it needs — the
    /// label column no longer depends on migration ordering — and the
    /// measurement columns must round-trip.
    #[test]
    fn fresh_db_insert_nudge_roundtrips_label_and_created_at() {
        let store = in_memory_store();
        store
            .create_session("sess-n", "2026-07-21T00:00:00Z", "Test call", None, None, "discovery")
            .expect("create session");

        let id = store
            .insert_nudge("sess-n", "⚠️", "Pitching", "Stop pitching", "critical", "pitching", "we love it", 12.5, Some("flag"), None)
            .expect("insert nudge");
        assert!(id > 0);

        let conn = store.conn.lock().expect("store mutex poisoned");
        let (label, created_at, dismissed, expanded): (String, Option<String>, i64, i64) = conn
            .query_row(
                "SELECT label, created_at, dismissed, expanded FROM nudges WHERE id = ?1",
                rusqlite::params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("query nudge");
        assert_eq!(label, "Pitching");
        let created_at = created_at.expect("created_at stamped at insert");
        assert!(
            chrono::DateTime::parse_from_rfc3339(&created_at).is_ok(),
            "created_at must be RFC3339 (same convention as guidance_cards): {created_at}"
        );
        assert_eq!(dismissed, 0);
        assert_eq!(expanded, 0);
    }

    /// Upgrade-in-place: a DB whose nudges table matches the ORIGINAL base
    /// schema (no label/created_at/dismissed/expanded) must, after
    /// init_schema's migrations, accept inserts and dismiss/expand updates.
    #[test]
    fn legacy_nudges_table_migrates_and_supports_interactions() {
        let store = Store::new(PathBuf::from(":memory:")).expect("open in-memory store");
        {
            let conn = store.conn.lock().expect("store mutex poisoned");
            conn.execute_batch(
                r#"
                CREATE TABLE sessions (
                    id TEXT PRIMARY KEY,
                    title TEXT NOT NULL DEFAULT 'Untitled session',
                    started_at TEXT NOT NULL,
                    ended_at TEXT,
                    duration_sec INTEGER NOT NULL DEFAULT 0,
                    status TEXT NOT NULL DEFAULT 'recording',
                    nudge_count INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE nudges (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                    emoji TEXT NOT NULL,
                    text TEXT NOT NULL,
                    severity TEXT NOT NULL,
                    rule TEXT NOT NULL,
                    evidence_quote TEXT NOT NULL DEFAULT '',
                    t_anchor REAL NOT NULL DEFAULT 0
                );
                INSERT INTO sessions (id, started_at) VALUES ('sess-old', '2026-01-01T00:00:00Z');
                INSERT INTO nudges (session_id, emoji, text, severity, rule)
                    VALUES ('sess-old', '❓', 'Old nudge', 'critical', 'pitching');
                "#,
            )
            .expect("create legacy schema");
        }

        store.init_schema().expect("migrate legacy schema");

        // Pre-migration row: label defaulted, created_at unknown (NULL).
        {
            let conn = store.conn.lock().expect("store mutex poisoned");
            let (label, created_at): (String, Option<String>) = conn
                .query_row(
                    "SELECT label, created_at FROM nudges WHERE session_id = 'sess-old'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .expect("query legacy nudge");
            assert_eq!(label, "");
            assert_eq!(created_at, None);
        }

        let id = store
            .insert_nudge("sess-old", "⚠️", "Dig deeper", "Ask for a specific example", "suggestion", "vague", "", 33.0, None, None)
            .expect("insert after migration");
        store.dismiss_nudge(id).expect("dismiss nudge");
        store.mark_nudge_expanded(id).expect("expand nudge");

        let counts = store
            .session_telemetry_counts("sess-old")
            .expect("telemetry counts");
        assert_eq!(counts.nudge_count, 2);
        assert_eq!(counts.dismissed_count, 0, "guidance-card dismissals only");
        assert_eq!(counts.nudge_dismissed_count, 1);
        assert_eq!(counts.nudge_expanded_count, 1);
    }

    #[test]
    fn dismiss_and_expand_missing_nudge_errors() {
        let store = in_memory_store();
        assert!(store.dismiss_nudge(999).is_err());
        assert!(store.mark_nudge_expanded(999).is_err());
    }

    #[test]
    fn coach_drop_counts_json_roundtrips() {
        let store = in_memory_store();
        store
            .create_session("sess-drops", "2026-07-21T00:00:00Z", "Test call", None, None, "discovery")
            .expect("create session");
        store
            .set_coach_drop_counts("sess-drops", "{\"gate_nudge\":2,\"gate_guidance\":1,\"debounce\":3,\"dwell\":0}")
            .expect("set drop counts");

        let conn = store.conn.lock().expect("store mutex poisoned");
        let json: Option<String> = conn
            .query_row(
                "SELECT coach_drop_counts_json FROM sessions WHERE id = 'sess-drops'",
                [],
                |row| row.get(0),
            )
            .expect("query drop counts");
        assert_eq!(
            json.as_deref(),
            Some("{\"gate_nudge\":2,\"gate_guidance\":1,\"debounce\":3,\"dwell\":0}")
        );
    }

    /// Pass 2 injects a `classification` key into stored tier-1 audit
    /// JSON. The composite score shown on session lists reads the stored
    /// blob through a Value getter chain — an extra top-level key must
    /// stay invisible to it, and scoreless flex reports must simply yield
    /// no composite rather than erroring.
    #[test]
    fn composite_survives_injected_classification_key() {
        let with_key = r#"{"scorecard":{"specificityScore":0.8,"pastEvidenceScore":0.6,"leadingQuestionRate":0.1,"hypotheticalAcceptanceRate":0.1},"classification":{"callType":"discovery","callTypeLabel":"discovery call","confidence":"high","realCall":true,"reasoning":"r"}}"#;
        let score = composite_from_audit_json(with_key).expect("scorecard still readable");
        assert!((0.0..=100.0).contains(&score));

        let flex = r#"{"mode":"flex","headline":"x","classification":{"callType":"other"}}"#;
        assert!(
            composite_from_audit_json(flex).is_none(),
            "scoreless flex reports have no composite score"
        );
    }
}
