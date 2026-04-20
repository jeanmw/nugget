// TODO: add field-level AES-GCM encryption before private beta
// (plaintext columns are fine for dogfooding)

use anyhow::{Context, Result};
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

pub mod crypto;
pub mod settings;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT 'Untitled session',
    started_at TEXT NOT NULL,
    ended_at TEXT,
    duration_sec INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'recording',
    nudge_count INTEGER NOT NULL DEFAULT 0
);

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
    text TEXT NOT NULL,
    severity TEXT NOT NULL,
    rule TEXT NOT NULL,
    evidence_quote TEXT NOT NULL DEFAULT '',
    t_anchor REAL NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_nudges_session ON nudges(session_id);

CREATE TABLE IF NOT EXISTS audits (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    audit_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audits_session ON audits(session_id);
"#;

// ── DTOs returned from Store queries ─────────────────────────────────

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
    #[serde(rename = "nudgeCount")]
    pub nudge_count: i64,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NudgeRow {
    pub id: i64,
    pub emoji: String,
    pub text: String,
    pub severity: String,
    pub rule: String,
    #[serde(rename = "evidenceQuote")]
    pub evidence_quote: String,
    #[serde(rename = "tAnchor")]
    pub t_anchor: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDetail {
    #[serde(flatten)]
    pub session: SessionSummary,
    pub utterances: Vec<UtteranceRow>,
    pub nudges: Vec<NudgeRow>,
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
        Ok(())
    }

    pub fn create_session(&self, id: &str, started_at: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO sessions (id, started_at) VALUES (?1, ?2)",
            rusqlite::params![id, started_at],
        )?;
        Ok(())
    }

    pub fn finish_session(&self, id: &str, ended_at: &str, duration_sec: i64) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        // Update nudge_count from actual nudge rows, then set status
        conn.execute(
            "UPDATE sessions SET
                status = 'complete',
                ended_at = ?2,
                duration_sec = ?3,
                nudge_count = (SELECT COUNT(*) FROM nudges WHERE session_id = ?1)
            WHERE id = ?1",
            rusqlite::params![id, ended_at, duration_sec],
        )?;
        Ok(())
    }

    pub fn insert_utterance(
        &self,
        session_id: &str,
        speaker: &str,
        text: &str,
        t_start: f64,
        t_end: f64,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO utterances (session_id, speaker, text, t_start, t_end) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![session_id, speaker, text, t_start, t_end],
        )?;
        Ok(())
    }

    pub fn insert_nudge(
        &self,
        session_id: &str,
        emoji: &str,
        text: &str,
        severity: &str,
        rule: &str,
        evidence_quote: &str,
        t_anchor: f64,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO nudges (session_id, emoji, text, severity, rule, evidence_quote, t_anchor) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![session_id, emoji, text, severity, rule, evidence_quote, t_anchor],
        )?;
        Ok(())
    }

    pub fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, title, started_at, ended_at, duration_sec, status, nudge_count
             FROM sessions ORDER BY started_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(SessionSummary {
                id: row.get(0)?,
                title: row.get(1)?,
                started_at: row.get(2)?,
                ended_at: row.get(3)?,
                duration_sec: row.get(4)?,
                status: row.get(5)?,
                nudge_count: row.get(6)?,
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
            "SELECT id, title, started_at, ended_at, duration_sec, status, nudge_count
             FROM sessions WHERE id = ?1",
            rusqlite::params![id],
            |row| {
                Ok(SessionSummary {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    started_at: row.get(2)?,
                    ended_at: row.get(3)?,
                    duration_sec: row.get(4)?,
                    status: row.get(5)?,
                    nudge_count: row.get(6)?,
                })
            },
        )?;

        let mut u_stmt = conn.prepare(
            "SELECT id, speaker, text, t_start, t_end, is_final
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
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut n_stmt = conn.prepare(
            "SELECT id, emoji, text, severity, rule, evidence_quote, t_anchor
             FROM nudges WHERE session_id = ?1 ORDER BY t_anchor ASC",
        )?;
        let nudges: Vec<NudgeRow> = n_stmt
            .query_map(rusqlite::params![id], |row| {
                Ok(NudgeRow {
                    id: row.get(0)?,
                    emoji: row.get(1)?,
                    text: row.get(2)?,
                    severity: row.get(3)?,
                    rule: row.get(4)?,
                    evidence_quote: row.get(5)?,
                    t_anchor: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        Ok(SessionDetail {
            session,
            utterances,
            nudges,
        })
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
}
