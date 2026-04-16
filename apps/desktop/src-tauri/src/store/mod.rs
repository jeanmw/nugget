use anyhow::{Context, Result};
use rusqlite::Connection;
use std::path::PathBuf;

pub mod crypto;
pub mod settings;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    started_at TEXT NOT NULL,
    ended_at TEXT,
    duration_sec INTEGER NOT NULL DEFAULT 0,
    counterpart_label TEXT,
    status TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS utterances (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    speaker TEXT NOT NULL,
    text_ciphertext BLOB NOT NULL,
    text_nonce BLOB NOT NULL,
    t_start REAL NOT NULL,
    t_end REAL NOT NULL,
    is_final INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_utterances_session ON utterances(session_id);

CREATE TABLE IF NOT EXISTS nudges (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    severity TEXT NOT NULL,
    body_ciphertext BLOB NOT NULL,
    body_nonce BLOB NOT NULL,
    t_anchor REAL NOT NULL,
    shown_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_nudges_session ON nudges(session_id);

CREATE TABLE IF NOT EXISTS audits (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    headline TEXT NOT NULL,
    body_ciphertext BLOB NOT NULL,
    body_nonce BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audits_session ON audits(session_id);

CREATE TABLE IF NOT EXISTS scorecards (
    audit_id TEXT PRIMARY KEY REFERENCES audits(id) ON DELETE CASCADE,
    specificity_score REAL NOT NULL,
    past_evidence_score REAL NOT NULL,
    founder_talk_ratio REAL NOT NULL,
    leading_question_rate REAL NOT NULL,
    hypothetical_acceptance_rate REAL NOT NULL
);
"#;

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn new(path: PathBuf) -> Result<Self> {
        let conn = Connection::open(&path)
            .with_context(|| format!("opening sqlite at {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Self { conn })
    }

    pub fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(SCHEMA_SQL)?;
        Ok(())
    }

    pub fn insert_session(&self, _session_id: &str) -> Result<()> {
        // TODO
        unimplemented!()
    }

    pub fn append_utterance(&self, _session_id: &str) -> Result<()> {
        // TODO
        unimplemented!()
    }

    pub fn insert_nudge(&self, _session_id: &str) -> Result<()> {
        // TODO
        unimplemented!()
    }

    pub fn insert_audit(&self, _session_id: &str) -> Result<()> {
        // TODO
        unimplemented!()
    }
}
