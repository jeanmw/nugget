//! Read-only access to a copy of the local dogfood SQLite DB plus the
//! saved custom-modes file. Never opens the DB writable — the harness
//! must be safe to point at the live app-data directory.

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;

use nugget_lib::coach::custom_mode::CustomMode;
use nugget_lib::store::UtteranceRow;

#[derive(Debug, Clone)]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    pub mode: String,
    pub started_at: String,
    pub duration_sec: i64,
    pub final_count: i64,
    /// MAX(t_end) over finalized utterances — transcript-time call length.
    pub last_t: f64,
}

/// The Pass 2 classification stored inside the latest audit's JSON, when
/// one exists. Carried as raw strings — it's a pseudo-label column for
/// human spot-checking, not something the harness re-parses into enums.
/// Only type/confidence surface in the CSV today; the rest are carried
/// so an analysis pass over the structs has the full stored verdict.
#[derive(Debug, Clone, Default)]
pub struct StoredClassification {
    pub call_type: Option<String>,
    pub confidence: Option<String>,
    #[allow(dead_code)]
    pub selling_party: Option<String>,
    #[allow(dead_code)]
    pub real_call: Option<bool>,
    #[allow(dead_code)]
    pub overridden: Option<bool>,
}

pub fn open_readonly(path: &Path) -> Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("open sqlite read-only at {}", path.display()))
}

const META_SELECT: &str = "SELECT s.id, s.title, COALESCE(s.mode, 'discovery'), s.started_at, \
     s.duration_sec, COUNT(*) AS final_count, MAX(u.t_end) AS last_t \
     FROM sessions s JOIN utterances u ON u.session_id = s.id AND u.is_final = 1";

fn row_to_meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionMeta> {
    Ok(SessionMeta {
        id: row.get(0)?,
        title: row.get(1)?,
        mode: row.get(2)?,
        started_at: row.get(3)?,
        duration_sec: row.get(4)?,
        final_count: row.get(5)?,
        last_t: row.get(6)?,
    })
}

/// Auto-select corpus sessions: enough finalized utterances and enough
/// transcript time to make prefix classification meaningful.
pub fn select_sessions(
    conn: &Connection,
    min_final: usize,
    min_duration_sec: f64,
    max_sessions: usize,
) -> Result<Vec<SessionMeta>> {
    let sql = format!(
        "{META_SELECT} GROUP BY s.id \
         HAVING COUNT(*) >= ?1 AND MAX(u.t_end) >= ?2 \
         ORDER BY s.started_at DESC LIMIT ?3"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        rusqlite::params![min_final as i64, min_duration_sec, max_sessions as i64],
        row_to_meta,
    )?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Resolve explicit `--sessions` prefixes (8+ chars) to session metadata.
/// A prefix matching zero sessions is an error; matching more than one is
/// an error too (ask for more characters) — silent ambiguity would make
/// run-to-run comparisons lie.
pub fn sessions_by_prefixes(conn: &Connection, prefixes: &[String]) -> Result<Vec<SessionMeta>> {
    let sql = format!("{META_SELECT} WHERE s.id LIKE ?1 || '%' GROUP BY s.id");
    let mut stmt = conn.prepare(&sql)?;
    let mut out = Vec::new();
    for prefix in prefixes {
        let rows = stmt.query_map(rusqlite::params![prefix], row_to_meta)?;
        let matches: Vec<SessionMeta> = rows.collect::<rusqlite::Result<_>>()?;
        match matches.len() {
            0 => anyhow::bail!("session prefix '{prefix}' matches no session"),
            1 => out.push(matches.into_iter().next().unwrap()),
            n => anyhow::bail!(
                "session prefix '{prefix}' is ambiguous ({n} matches) — use more characters"
            ),
        }
    }
    Ok(out)
}

pub fn load_utterances(conn: &Connection, session_id: &str) -> Result<Vec<UtteranceRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, speaker, text, t_start, t_end, is_final, remote_label \
         FROM utterances WHERE session_id = ?1 AND is_final = 1 ORDER BY t_start",
    )?;
    let rows = stmt.query_map(rusqlite::params![session_id], |row| {
        Ok(UtteranceRow {
            id: row.get(0)?,
            speaker: row.get(1)?,
            text: row.get(2)?,
            t_start: row.get(3)?,
            t_end: row.get(4)?,
            is_final: row.get::<_, i64>(5)? != 0,
            remote_label: row.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// The Pass 2 pseudo-label: `.classification` from the latest stored
/// audit JSON, if the session has one.
pub fn stored_classification(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<StoredClassification>> {
    let mut stmt = conn.prepare(
        "SELECT audit_json FROM audits WHERE session_id = ?1 ORDER BY created_at DESC LIMIT 1",
    )?;
    let mut rows = stmt.query(rusqlite::params![session_id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let json: String = row.get(0)?;
    let parsed: serde_json::Value = match serde_json::from_str(&json) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let Some(c) = parsed.get("classification") else {
        return Ok(None);
    };
    let s = |key: &str| c.get(key).and_then(|v| v.as_str()).map(str::to_string);
    Ok(Some(StoredClassification {
        call_type: s("callType"),
        confidence: s("confidence"),
        selling_party: s("sellingParty"),
        real_call: c.get("realCall").and_then(|v| v.as_bool()),
        overridden: c.get("overridden").and_then(|v| v.as_bool()),
    }))
}

/// Load the user's saved custom modes from a `custom_modes.json`-shaped
/// file. Missing/empty file → empty vec (the caller warns in the report).
/// Parsed directly (same `{"modes":[…]}` shape as `store::custom_modes`)
/// so `--modes` can point at any filename, not just the canonical one.
pub fn load_custom_modes(path: &Path) -> Result<Vec<CustomMode>> {
    #[derive(Deserialize)]
    struct ModesFile {
        #[serde(default)]
        modes: Vec<CustomMode>,
    }
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bytes =
        std::fs::read(path).with_context(|| format!("reading modes file {}", path.display()))?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let file: ModesFile = serde_json::from_slice(&bytes)
        .with_context(|| format!("parsing modes file {}", path.display()))?;
    Ok(file.modes)
}
