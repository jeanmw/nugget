//! Study 4 — labeled nudge-quality regression. Joins the human/CC label
//! seed files against the dogfood DB (`--join`), then scores a set of
//! fired nudges/cards against those labels in one of two ways:
//! `--baseline` scores the ORIGINAL persisted nudges/cards straight from
//! the DB (zero API calls — a scorer sanity check that must reproduce the
//! review's rating distribution), and the default replay mode replays the
//! labeled sessions through the CURRENT production coach prompt via
//! `drive_replay` and scores what fires (costs API tokens).
//!
//! Replay covers ONLY the coach-loop nudge surface — no guidance loop, no
//! General deterministic observer — so card labels are scored in baseline
//! mode only.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use nugget_lib::coach::coach_loop::{parse_nudge_text, SYSTEM_PROMPT as DISCOVERY_COACH_PROMPT};
use nugget_lib::coach::compose_system_prompt;
use nugget_lib::coach::custom_mode::CustomMode;
use nugget_lib::coach::prompts;
use nugget_lib::coach::replay::drive_replay;

use crate::corpus;
use crate::model::AnthropicClient;
use crate::study2::{to_utterances, COACH_MAX_TOKENS};

/// A fired item may match a label only within this transcript-time window.
pub const T_WINDOW_SECS: f64 = 45.0;
/// Fuzzy text-similarity floor for fired→label matching (replay mode).
pub const SIM_THRESHOLD: f64 = 0.55;
/// Containment floor for gold snippet→DB-row matching in `--join`.
pub const JOIN_SIM_THRESHOLD: f64 = 0.55;

pub struct S4Config {
    pub db: PathBuf,
    pub out: PathBuf,
    pub seeds: PathBuf,
    pub labels: PathBuf,
    pub join: bool,
    pub baseline: bool,
    pub sessions: Vec<String>,
    pub modes_path: PathBuf,
    pub model: String,
    pub concurrency: usize,
    pub dry_run: bool,
}

pub async fn run(cfg: S4Config) -> Result<()> {
    if cfg.join {
        return join_seeds(&cfg);
    }
    if cfg.baseline {
        return baseline(&cfg);
    }
    replay(&cfg).await
}

// ── Text similarity ──────────────────────────────────────────────────

fn norm_tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

fn token_set(s: &str) -> HashSet<String> {
    norm_tokens(s).into_iter().collect()
}

/// Char trigrams over the whitespace-normalized lowercase text. Short
/// normalized strings (<3 chars) degrade to a single-element set so exact
/// matches still score 1.0.
fn trigram_set(s: &str) -> HashSet<String> {
    let norm = norm_tokens(s).join(" ");
    let chars: Vec<char> = norm.chars().collect();
    if chars.is_empty() {
        return HashSet::new();
    }
    if chars.len() < 3 {
        return std::iter::once(norm).collect();
    }
    chars.windows(3).map(|w| w.iter().collect()).collect()
}

fn set_jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count();
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

/// How much of `needle` is inside `hay` (asymmetric): for snippet→row
/// matching, where the snippet is expected to be a fragment of the row.
fn set_containment(needle: &HashSet<String>, hay: &HashSet<String>) -> f64 {
    if needle.is_empty() {
        return 0.0;
    }
    needle.intersection(hay).count() as f64 / needle.len() as f64
}

/// Symmetric similarity used by the replay scorer: max of normalized
/// token-set Jaccard and char-trigram Jaccard.
pub fn text_similarity(a: &str, b: &str) -> f64 {
    let tok = set_jaccard(&token_set(a), &token_set(b));
    let tri = set_jaccard(&trigram_set(a), &trigram_set(b));
    tok.max(tri)
}

/// Asymmetric snippet score used by `--join`: max containment of the
/// snippet's tokens/trigrams in the row's `text`, secondarily its
/// `evidence_quote`. A verbatim fragment scores 1.0.
pub fn snippet_score(snippet: &str, row_text: &str, row_evidence: &str) -> f64 {
    let s_tok = token_set(snippet);
    let s_tri = trigram_set(snippet);
    let against = |hay: &str| -> f64 {
        set_containment(&s_tok, &token_set(hay)).max(set_containment(&s_tri, &trigram_set(hay)))
    };
    against(row_text).max(against(row_evidence))
}

// ── Rule normalizer ──────────────────────────────────────────────────

fn is_rule_id(tok: &str) -> bool {
    let Some((alpha, num)) = tok.split_once('-') else {
        return false;
    };
    !alpha.is_empty()
        && alpha.chars().all(|c| c.is_ascii_alphabetic())
        && !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
}

/// Normalize a rule string for equality matching: lowercase, trim, strip a
/// trailing parenthetical and a trailing "variant", collapse whitespace;
/// if the rule starts with an id-like token (`vc-09`, `nug-01`, `gen-05`,
/// `pf-03`) the id token alone is the identity.
pub fn normalize_rule(rule: &str) -> String {
    let mut s = rule.trim().to_lowercase();
    if s.ends_with(')') {
        if let Some(open) = s.rfind('(') {
            s.truncate(open);
        }
    }
    let mut s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(stripped) = s.strip_suffix(" variant") {
        s = stripped.trim_end().to_string();
    }
    let first = s
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
    if is_rule_id(first) {
        return first.to_string();
    }
    s
}

// ── Merged labels file ───────────────────────────────────────────────

/// One label in the merged `labels.json`. Resolved items carry the DB
/// row's fields; unresolved items (Jean's machine, or snippets that
/// didn't match) keep their seed fields so a later join can pick them up.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabelItem {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Seed session key (gold hints) — kept on unresolved items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_quote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t_anchor: Option<f64>,
    pub rating: u8,
    pub source: String,
    pub resolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_snippet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unresolved_reason: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MergedLabels {
    pub generated_from: Vec<String>,
    pub items: Vec<LabelItem>,
}

pub fn load_labels(path: &Path) -> Result<MergedLabels> {
    let bytes =
        std::fs::read(path).with_context(|| format!("reading labels file {}", path.display()))?;
    serde_json::from_slice(&bytes)
        .with_context(|| format!("parsing labels file {}", path.display()))
}

/// The scoring view of a resolved label.
#[derive(Debug, Clone)]
pub struct ResolvedLabel {
    pub kind: String,
    pub db_id: i64,
    pub session_id: String,
    pub rule: String,
    pub text: String,
    pub t_anchor: f64,
    pub rating: u8,
    pub source: String,
}

pub fn resolved_labels(merged: &MergedLabels) -> Vec<ResolvedLabel> {
    merged
        .items
        .iter()
        .filter(|i| i.resolved)
        .filter_map(|i| {
            Some(ResolvedLabel {
                kind: i.kind.clone(),
                db_id: i.db_id?,
                session_id: i.session_id.clone()?,
                rule: i.rule.clone().unwrap_or_default(),
                text: i.text.clone().unwrap_or_default(),
                t_anchor: i.t_anchor.unwrap_or(0.0),
                rating: i.rating,
                source: i.source.clone(),
            })
        })
        .collect()
}

// ── Seed files ───────────────────────────────────────────────────────

#[derive(Deserialize)]
struct SilverSeed {
    sessions: HashMap<String, SilverSession>,
    items: Vec<SilverItem>,
}

#[derive(Deserialize)]
struct SilverSession {
    session_prefix: String,
}

#[derive(Deserialize)]
struct SilverItem {
    kind: String,
    db_id: i64,
    rating: u8,
    call: String,
}

#[derive(Deserialize)]
struct GoldSeed {
    session_hints: HashMap<String, GoldHint>,
    items: Vec<GoldItem>,
}

#[derive(Deserialize)]
struct GoldHint {
    machine: String,
    session_prefix: Option<String>,
    #[serde(default)]
    title_contains: String,
    #[serde(default)]
    date: String,
}

#[derive(Deserialize)]
struct GoldItem {
    session: String,
    kind: String,
    text_snippet: String,
    rating: u8,
    #[serde(default)]
    note: Option<String>,
}

// ── DB access ────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct DbItem {
    kind: &'static str,
    db_id: i64,
    session_id: String,
    /// `nudges.rule` for nudges; `guidance_cards.kind` for cards.
    rule: String,
    text: String,
    evidence_quote: String,
    t_anchor: f64,
}

fn fetch_item(conn: &Connection, kind: &str, db_id: i64) -> Result<Option<DbItem>> {
    let (sql, k): (&str, &'static str) = match kind {
        "nudge" => (
            "SELECT session_id, rule, text, evidence_quote, t_anchor FROM nudges WHERE id = ?1",
            "nudge",
        ),
        "card" => (
            "SELECT session_id, kind, text, evidence_quote, t_anchor FROM guidance_cards WHERE id = ?1",
            "card",
        ),
        other => anyhow::bail!("unknown label kind '{other}'"),
    };
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query([db_id])?;
    match rows.next()? {
        None => Ok(None),
        Some(row) => Ok(Some(DbItem {
            kind: k,
            db_id,
            session_id: row.get(0)?,
            rule: row.get(1)?,
            text: row.get(2)?,
            evidence_quote: row.get(3)?,
            t_anchor: row.get(4)?,
        })),
    }
}

fn load_session_items(conn: &Connection, session_id: &str) -> Result<Vec<DbItem>> {
    let mut out = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT id, rule, text, evidence_quote, t_anchor FROM nudges \
         WHERE session_id = ?1 ORDER BY t_anchor, id",
    )?;
    let rows = stmt.query_map([session_id], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, f64>(4)?,
        ))
    })?;
    for r in rows {
        let (db_id, rule, text, evidence_quote, t_anchor) = r?;
        out.push(DbItem {
            kind: "nudge",
            db_id,
            session_id: session_id.to_string(),
            rule,
            text,
            evidence_quote,
            t_anchor,
        });
    }
    let mut stmt = conn.prepare(
        "SELECT id, kind, text, evidence_quote, t_anchor FROM guidance_cards \
         WHERE session_id = ?1 ORDER BY t_anchor, id",
    )?;
    let rows = stmt.query_map([session_id], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, f64>(4)?,
        ))
    })?;
    for r in rows {
        let (db_id, rule, text, evidence_quote, t_anchor) = r?;
        out.push(DbItem {
            kind: "card",
            db_id,
            session_id: session_id.to_string(),
            rule,
            text,
            evidence_quote,
            t_anchor,
        });
    }
    Ok(out)
}

fn resolve_prefix(conn: &Connection, prefix: &str) -> Result<String> {
    let mut stmt = conn.prepare("SELECT id FROM sessions WHERE id LIKE ?1 || '%'")?;
    let ids: Vec<String> = stmt
        .query_map([prefix], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    match ids.len() {
        0 => anyhow::bail!("session prefix '{prefix}' matches no session"),
        1 => Ok(ids.into_iter().next().unwrap()),
        n => anyhow::bail!("session prefix '{prefix}' is ambiguous ({n} matches)"),
    }
}

struct S4SessionMeta {
    title: String,
    mode: String,
    auto_coach_label: Option<String>,
    is_practice: bool,
}

fn session_meta(conn: &Connection, id: &str) -> Result<S4SessionMeta> {
    conn.query_row(
        "SELECT title, COALESCE(mode, 'discovery'), auto_coach_label, \
         COALESCE(is_practice, 0) FROM sessions WHERE id = ?1",
        [id],
        |row| {
            Ok(S4SessionMeta {
                title: row.get(0)?,
                mode: row.get(1)?,
                auto_coach_label: row.get(2)?,
                is_practice: row.get::<_, i64>(3)? != 0,
            })
        },
    )
    .with_context(|| format!("loading session row {id}"))
}

fn session_last_t(conn: &Connection, id: &str) -> Result<f64> {
    conn.query_row(
        "SELECT COALESCE(MAX(t_end), 0) FROM utterances WHERE session_id = ?1 AND is_final = 1",
        [id],
        |r| r.get(0),
    )
    .with_context(|| format!("loading last_t for {id}"))
}

// ── Join ─────────────────────────────────────────────────────────────

fn short(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        format!("{t}…")
    } else {
        t
    }
}

fn id8(id: &str) -> String {
    id.chars().take(8).collect()
}

fn resolve_hint(conn: &Connection, hint: &GoldHint) -> std::result::Result<String, String> {
    if let Some(p) = &hint.session_prefix {
        return resolve_prefix(conn, p).map_err(|e| format!("{e:#}"));
    }
    if hint.title_contains.is_empty() {
        return Err("hint has neither session_prefix nor title_contains".to_string());
    }
    let mut stmt = conn
        .prepare("SELECT id, started_at FROM sessions WHERE title LIKE '%' || ?1 || '%'")
        .map_err(|e| e.to_string())?;
    let matches: Vec<(String, String)> = stmt
        .query_map([&hint.title_contains], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())?;
    match matches.len() {
        0 => Err(format!("no session title contains '{}'", hint.title_contains)),
        1 => Ok(matches.into_iter().next().unwrap().0),
        _ => {
            let dated: Vec<&(String, String)> = matches
                .iter()
                .filter(|(_, started)| started.starts_with(&hint.date))
                .collect();
            match dated.len() {
                1 => Ok(dated[0].0.clone()),
                n => Err(format!(
                    "title '{}' matches {} sessions ({} after date filter '{}')",
                    hint.title_contains,
                    matches.len(),
                    n,
                    hint.date,
                )),
            }
        }
    }
}

fn join_seeds(cfg: &S4Config) -> Result<()> {
    let conn = corpus::open_readonly(&cfg.db)?;
    let silver_path = cfg.seeds.join("silver-seed.json");
    let gold_path = cfg.seeds.join("gold-seed.json");
    let silver: SilverSeed = serde_json::from_slice(
        &std::fs::read(&silver_path)
            .with_context(|| format!("reading {}", silver_path.display()))?,
    )
    .with_context(|| format!("parsing {}", silver_path.display()))?;
    let gold: GoldSeed = serde_json::from_slice(
        &std::fs::read(&gold_path).with_context(|| format!("reading {}", gold_path.display()))?,
    )
    .with_context(|| format!("parsing {}", gold_path.display()))?;

    let mut items: Vec<LabelItem> = Vec::new();

    // ── Silver: direct db_id lookups ─────────────────────────────────
    let mut call_ids: HashMap<String, String> = HashMap::new();
    for (call, sess) in &silver.sessions {
        match resolve_prefix(&conn, &sess.session_prefix) {
            Ok(id) => {
                call_ids.insert(call.clone(), id);
            }
            Err(e) => println!("[join] silver session {call}: {e:#}"),
        }
    }

    let mut silver_ok = 0usize;
    let mut silver_missing: Vec<String> = Vec::new();
    let mut silver_mismatch: Vec<String> = Vec::new();
    for it in &silver.items {
        match fetch_item(&conn, &it.kind, it.db_id)? {
            None => {
                silver_missing.push(format!("{} #{} ({})", it.kind, it.db_id, it.call));
                items.push(LabelItem {
                    kind: it.kind.clone(),
                    db_id: Some(it.db_id),
                    session_id: None,
                    session: Some(it.call.clone()),
                    rule: None,
                    text: None,
                    evidence_quote: None,
                    t_anchor: None,
                    rating: it.rating,
                    source: "silver".to_string(),
                    resolved: false,
                    machine: Some("aylon".to_string()),
                    text_snippet: None,
                    note: None,
                    unresolved_reason: Some(format!("db_id {} not found in {} table", it.db_id, it.kind)),
                });
            }
            Some(row) => {
                let expected = call_ids.get(&it.call);
                let mut note = None;
                if expected != Some(&row.session_id) {
                    silver_mismatch.push(format!(
                        "{} #{}: seed says {} ({}) but row is in session {}",
                        it.kind,
                        it.db_id,
                        it.call,
                        expected.map(|s| id8(s)).unwrap_or_else(|| "?".to_string()),
                        id8(&row.session_id),
                    ));
                    note = Some(format!(
                        "seed call mapping mismatch: expected {}, row is in {}",
                        it.call,
                        id8(&row.session_id)
                    ));
                }
                silver_ok += 1;
                items.push(LabelItem {
                    kind: row.kind.to_string(),
                    db_id: Some(row.db_id),
                    session_id: Some(row.session_id.clone()),
                    session: None,
                    rule: Some(row.rule.clone()),
                    text: Some(row.text.clone()),
                    evidence_quote: Some(row.evidence_quote.clone()),
                    t_anchor: Some(row.t_anchor),
                    rating: it.rating,
                    source: "silver".to_string(),
                    resolved: true,
                    machine: Some("aylon".to_string()),
                    text_snippet: None,
                    note,
                    unresolved_reason: None,
                });
            }
        }
    }

    // ── Gold: fuzzy snippet matching within the hinted session ───────
    let mut gold_matched = 0usize;
    let mut gold_jean = 0usize;
    let mut gold_unmatched: Vec<String> = Vec::new();

    // Resolve aylon hints once; remember failures per session key.
    let mut hint_ids: HashMap<String, std::result::Result<String, String>> = HashMap::new();
    for (key, hint) in &gold.session_hints {
        if hint.machine != "jean" {
            hint_ids.insert(key.clone(), resolve_hint(&conn, hint));
        }
    }

    // Group aylon items per session key for greedy per-session assignment.
    let mut by_session: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, it) in gold.items.iter().enumerate() {
        let machine = gold
            .session_hints
            .get(&it.session)
            .map(|h| h.machine.as_str())
            .unwrap_or("unknown");
        if machine == "jean" {
            gold_jean += 1;
            items.push(LabelItem {
                kind: it.kind.clone(),
                db_id: None,
                session_id: None,
                session: Some(it.session.clone()),
                rule: None,
                text: None,
                evidence_quote: None,
                t_anchor: None,
                rating: it.rating,
                source: "gold".to_string(),
                resolved: false,
                machine: Some("jean".to_string()),
                text_snippet: Some(it.text_snippet.clone()),
                note: it.note.clone(),
                unresolved_reason: None,
            });
        } else {
            by_session.entry(it.session.clone()).or_default().push(idx);
        }
    }

    for (key, item_idxs) in &by_session {
        let session_id = match hint_ids.get(key) {
            Some(Ok(id)) => id.clone(),
            other => {
                let reason = match other {
                    Some(Err(e)) => e.clone(),
                    _ => format!("no session hint '{key}' in gold seed"),
                };
                println!("[join] gold session '{key}' unresolved: {reason}");
                for &idx in item_idxs {
                    let it = &gold.items[idx];
                    gold_unmatched.push(format!(
                        "{key}: \"{}\" — session hint unresolved",
                        short(&it.text_snippet, 60)
                    ));
                    items.push(unresolved_gold(it, Some(reason.clone())));
                }
                continue;
            }
        };
        let rows = load_session_items(&conn, &session_id)?;

        // All (item, row) candidate pairs with kind compatibility.
        let mut pairs: Vec<(usize, usize, f64)> = Vec::new(); // (item_idx, row_idx, score)
        for &idx in item_idxs {
            let it = &gold.items[idx];
            for (ri, row) in rows.iter().enumerate() {
                if it.kind != "any" && it.kind != row.kind {
                    continue;
                }
                let score = snippet_score(&it.text_snippet, &row.text, &row.evidence_quote);
                pairs.push((idx, ri, score));
            }
        }
        let mut eligible: Vec<&(usize, usize, f64)> =
            pairs.iter().filter(|(_, _, s)| *s >= JOIN_SIM_THRESHOLD).collect();
        eligible.sort_by(|a, b| {
            b.2.partial_cmp(&a.2)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
                .then(a.1.cmp(&b.1))
        });
        let mut used_item: HashSet<usize> = HashSet::new();
        let mut used_row: HashSet<usize> = HashSet::new();
        let mut assigned: HashMap<usize, (usize, f64)> = HashMap::new(); // item -> (row, score)
        for (idx, ri, score) in eligible {
            if used_item.contains(idx) || used_row.contains(ri) {
                continue;
            }
            used_item.insert(*idx);
            used_row.insert(*ri);
            assigned.insert(*idx, (*ri, *score));
        }

        for &idx in item_idxs {
            let it = &gold.items[idx];
            match assigned.get(&idx) {
                Some((ri, _score)) => {
                    let row = &rows[*ri];
                    gold_matched += 1;
                    items.push(LabelItem {
                        kind: row.kind.to_string(),
                        db_id: Some(row.db_id),
                        session_id: Some(row.session_id.clone()),
                        session: Some(it.session.clone()),
                        rule: Some(row.rule.clone()),
                        text: Some(row.text.clone()),
                        evidence_quote: Some(row.evidence_quote.clone()),
                        t_anchor: Some(row.t_anchor),
                        rating: it.rating,
                        source: "gold".to_string(),
                        resolved: true,
                        machine: Some("aylon".to_string()),
                        text_snippet: Some(it.text_snippet.clone()),
                        note: it.note.clone(),
                        unresolved_reason: None,
                    });
                }
                None => {
                    // Best candidate regardless of threshold/claims, for
                    // human snippet-fixing.
                    let best = pairs
                        .iter()
                        .filter(|(i, _, _)| i == &idx)
                        .max_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));
                    let detail = match best {
                        Some((_, ri, score)) => {
                            let row = &rows[*ri];
                            let claimed = used_row.contains(ri);
                            format!(
                                "best candidate {} #{} (sim {:.2}{}): \"{}\"",
                                row.kind,
                                row.db_id,
                                score,
                                if claimed { ", claimed by another gold item" } else { "" },
                                short(&row.text, 70),
                            )
                        }
                        None => "no candidate rows in session".to_string(),
                    };
                    gold_unmatched.push(format!(
                        "{key}: \"{}\" — {detail}",
                        short(&it.text_snippet, 60)
                    ));
                    items.push(unresolved_gold(it, Some(detail)));
                }
            }
        }
    }

    // ── Gold overrides silver on the same (kind, db_id) ──────────────
    let gold_keys: HashSet<(String, i64)> = items
        .iter()
        .filter(|i| i.resolved && i.source == "gold")
        .filter_map(|i| Some((i.kind.clone(), i.db_id?)))
        .collect();
    let before = items.len();
    items.retain(|i| {
        !(i.source == "silver"
            && i.resolved
            && i.db_id.is_some()
            && gold_keys.contains(&(i.kind.clone(), i.db_id.unwrap())))
    });
    let overridden = before - items.len();

    let merged = MergedLabels {
        generated_from: vec!["silver-seed.json".to_string(), "gold-seed.json".to_string()],
        items,
    };
    let out_path = cfg.seeds.join("labels.json");
    std::fs::write(&out_path, serde_json::to_string_pretty(&merged)?)
        .with_context(|| format!("write {}", out_path.display()))?;

    // ── Stats ────────────────────────────────────────────────────────
    println!("\n[join] wrote {}", out_path.display());
    println!(
        "[join] silver: {silver_ok}/{} resolved by db_id, {} missing, {} session-mismatch",
        silver.items.len(),
        silver_missing.len(),
        silver_mismatch.len(),
    );
    for m in &silver_missing {
        println!("  MISSING  {m}");
    }
    for m in &silver_mismatch {
        println!("  MISMATCH {m}");
    }
    let gold_aylon_total = gold.items.len() - gold_jean;
    println!(
        "[join] gold:   {gold_matched}/{gold_aylon_total} aylon snippets matched, {} unmatched, {gold_jean} jean items kept unresolved",
        gold_unmatched.len(),
    );
    for u in &gold_unmatched {
        println!("  UNMATCHED {u}");
    }
    println!("[join] gold overrode {overridden} silver label(s) on the same (kind, db_id)");
    let resolved_total = merged.items.iter().filter(|i| i.resolved).count();
    println!(
        "[join] merged file: {resolved_total} resolved label(s), {} total item(s)",
        merged.items.len()
    );
    Ok(())
}

fn unresolved_gold(it: &GoldItem, reason: Option<String>) -> LabelItem {
    LabelItem {
        kind: it.kind.clone(),
        db_id: None,
        session_id: None,
        session: Some(it.session.clone()),
        rule: None,
        text: None,
        evidence_quote: None,
        t_anchor: None,
        rating: it.rating,
        source: "gold".to_string(),
        resolved: false,
        machine: Some("aylon".to_string()),
        text_snippet: Some(it.text_snippet.clone()),
        note: it.note.clone(),
        unresolved_reason: reason,
    }
}

// ── Scoring ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct Fired {
    pub kind: String,
    /// Set in baseline mode (persisted rows); None for replayed nudges.
    pub db_id: Option<i64>,
    pub t_anchor: f64,
    pub rule: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy)]
pub struct MatchResult {
    pub label_idx: usize,
    pub similarity: f64,
    pub t_diff: f64,
}

/// Baseline matching: exact (kind, db_id) identity. Ratings came from
/// these exact rows, so this is definitionally near-100% for silver.
pub fn match_by_db_id(fired: &[Fired], labels: &[ResolvedLabel]) -> Vec<Option<MatchResult>> {
    let mut used_label: HashSet<usize> = HashSet::new();
    fired
        .iter()
        .map(|f| {
            let Some(db_id) = f.db_id else { return None };
            let hit = labels
                .iter()
                .enumerate()
                .find(|(li, l)| !used_label.contains(li) && l.kind == f.kind && l.db_id == db_id);
            hit.map(|(li, _)| {
                used_label.insert(li);
                MatchResult {
                    label_idx: li,
                    similarity: 1.0,
                    t_diff: 0.0,
                }
            })
        })
        .collect()
}

/// Replay matching: a fired item may match a label in the same session
/// when |t_anchor delta| <= 45s AND (normalized rules are equal OR text
/// similarity >= 0.55). Greedy by similarity (ties: smaller t delta);
/// each label matches at most one fired item and vice versa.
pub fn match_fuzzy(fired: &[Fired], labels: &[ResolvedLabel]) -> Vec<Option<MatchResult>> {
    let mut pairs: Vec<(usize, usize, f64, f64)> = Vec::new(); // (fi, li, sim, t_diff)
    for (fi, f) in fired.iter().enumerate() {
        let f_rule = normalize_rule(&f.rule);
        for (li, l) in labels.iter().enumerate() {
            let t_diff = (f.t_anchor - l.t_anchor).abs();
            if t_diff > T_WINDOW_SECS {
                continue;
            }
            let sim = text_similarity(&f.text, &l.text);
            let rule_eq = !f_rule.is_empty() && f_rule == normalize_rule(&l.rule);
            if rule_eq || sim >= SIM_THRESHOLD {
                pairs.push((fi, li, sim, t_diff));
            }
        }
    }
    pairs.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.0.cmp(&b.0))
            .then(a.1.cmp(&b.1))
    });
    let mut out: Vec<Option<MatchResult>> = vec![None; fired.len()];
    let mut used_label: HashSet<usize> = HashSet::new();
    for (fi, li, sim, t_diff) in pairs {
        if out[fi].is_some() || used_label.contains(&li) {
            continue;
        }
        used_label.insert(li);
        out[fi] = Some(MatchResult {
            label_idx: li,
            similarity: sim,
            t_diff,
        });
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
pub enum RunMode {
    Baseline,
    Replay,
}

impl RunMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            RunMode::Baseline => "baseline",
            RunMode::Replay => "replay",
        }
    }
}

pub struct SessionResult {
    pub session_id: String,
    pub title: String,
    pub mode: String,
    pub last_t: f64,
    pub labels: Vec<ResolvedLabel>,
    pub fired: Vec<Fired>,
    /// Index-aligned with `fired`.
    pub matches: Vec<Option<MatchResult>>,
    pub tick_errors: usize,
}

impl SessionResult {
    pub fn label_matched(&self) -> Vec<bool> {
        let mut v = vec![false; self.labels.len()];
        for m in self.matches.iter().flatten() {
            v[m.label_idx] = true;
        }
        v
    }
}

pub struct Study4Output {
    pub mode: RunMode,
    pub db_note: String,
    pub labels_note: String,
    pub model: Option<String>,
    pub sessions: Vec<SessionResult>,
    /// (session id or hint, reason) — sessions in the labels file we
    /// could not score.
    pub skipped: Vec<(String, String)>,
    pub unresolved_labels: usize,
    pub notes: Vec<String>,
    pub usage: (u64, u64, u64, u64),
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Bucket {
    pub total: usize,
    pub matched: usize,
}

/// Per-rating label buckets (index = rating - 1), filtered to one label
/// source or combined.
#[derive(Debug, Default, Clone, Copy)]
pub struct SplitStats {
    pub r: [Bucket; 5],
}

impl SplitStats {
    pub fn noise(&self) -> Bucket {
        Bucket {
            total: self.r[3].total + self.r[4].total,
            matched: self.r[3].matched + self.r[4].matched,
        }
    }
}

pub fn split_stats(sessions: &[SessionResult], source: Option<&str>) -> SplitStats {
    let mut out = SplitStats::default();
    for s in sessions {
        let matched = s.label_matched();
        for (l, m) in s.labels.iter().zip(matched) {
            if let Some(src) = source {
                if l.source != src {
                    continue;
                }
            }
            let idx = (l.rating.clamp(1, 5) - 1) as usize;
            out.r[idx].total += 1;
            if m {
                out.r[idx].matched += 1;
            }
        }
    }
    out
}

// ── Session selection shared by baseline / replay ────────────────────

fn labeled_sessions(
    labels: Vec<ResolvedLabel>,
    prefixes: &[String],
) -> BTreeMap<String, Vec<ResolvedLabel>> {
    let mut by_session: BTreeMap<String, Vec<ResolvedLabel>> = BTreeMap::new();
    for l in labels {
        if !prefixes.is_empty() && !prefixes.iter().any(|p| l.session_id.starts_with(p.as_str())) {
            continue;
        }
        by_session.entry(l.session_id.clone()).or_default().push(l);
    }
    by_session
}

// ── Baseline ─────────────────────────────────────────────────────────

fn baseline(cfg: &S4Config) -> Result<()> {
    let conn = corpus::open_readonly(&cfg.db)?;
    let merged = load_labels(&cfg.labels)?;
    let unresolved_labels = merged.items.iter().filter(|i| !i.resolved).count();
    let by_session = labeled_sessions(resolved_labels(&merged), &cfg.sessions);
    if by_session.is_empty() {
        anyhow::bail!("no resolved labels matched the session filter");
    }

    let mut sessions = Vec::new();
    let mut skipped = Vec::new();
    let mut notes = Vec::new();
    for (sid, labels) in by_session {
        let meta = match session_meta(&conn, &sid) {
            Ok(m) => m,
            Err(e) => {
                skipped.push((id8(&sid), format!("session row unavailable: {e:#}")));
                continue;
            }
        };
        if let Some(label) = &meta.auto_coach_label {
            notes.push(format!(
                "`{}` was live auto-coach-swapped (\"{label}\") — its persisted items came from that coach",
                id8(&sid)
            ));
        }
        let last_t = session_last_t(&conn, &sid).unwrap_or(0.0);
        let fired: Vec<Fired> = load_session_items(&conn, &sid)?
            .into_iter()
            .map(|r| Fired {
                kind: r.kind.to_string(),
                db_id: Some(r.db_id),
                t_anchor: r.t_anchor,
                rule: r.rule,
                text: r.text,
            })
            .collect();
        let matches = match_by_db_id(&fired, &labels);
        sessions.push(SessionResult {
            session_id: sid,
            title: meta.title,
            mode: meta.mode,
            last_t,
            labels,
            fired,
            matches,
            tick_errors: 0,
        });
    }

    let out = Study4Output {
        mode: RunMode::Baseline,
        db_note: cfg.db.display().to_string(),
        labels_note: cfg.labels.display().to_string(),
        model: None,
        sessions,
        skipped,
        unresolved_labels,
        notes,
        usage: (0, 0, 0, 0),
    };
    write_outputs(cfg, &out)
}

// ── Replay ───────────────────────────────────────────────────────────

fn resolve_prompt(mode: &str, modes: &[CustomMode]) -> std::result::Result<String, String> {
    let base = match mode {
        "discovery" => DISCOVERY_COACH_PROMPT.to_string(),
        "sales" => prompts::sales::coach_system_prompt(),
        "fundraising" => prompts::fundraising::coach_system_prompt(),
        "general" => prompts::general::coach_system_prompt(),
        other => {
            let Some(id) = other.strip_prefix("custom:").filter(|id| !id.is_empty()) else {
                return Err(format!("unknown session mode '{other}'"));
            };
            let Some(cm) = modes.iter().find(|m| m.id == id) else {
                return Err(format!("custom mode '{id}' not found in modes file"));
            };
            prompts::custom::coach_system_prompt(cm)
        }
    };
    // Same wrapping as study 2: no founder context / live summary, so all
    // sessions replay under identical conditions.
    Ok(compose_system_prompt(&base, None, None))
}

async fn replay(cfg: &S4Config) -> Result<()> {
    let conn = corpus::open_readonly(&cfg.db)?;
    let merged = load_labels(&cfg.labels)?;
    let unresolved_labels = merged.items.iter().filter(|i| !i.resolved).count();
    // Replay drives only the coach loop — card labels can't be scored.
    let nudge_labels: Vec<ResolvedLabel> = resolved_labels(&merged)
        .into_iter()
        .filter(|l| l.kind == "nudge")
        .collect();
    let by_session = labeled_sessions(nudge_labels, &cfg.sessions);
    if by_session.is_empty() {
        anyhow::bail!("no resolved nudge labels matched the session filter");
    }
    let modes = corpus::load_custom_modes(&cfg.modes_path).unwrap_or_default();

    struct Planned {
        sid: String,
        labels: Vec<ResolvedLabel>,
        meta: S4SessionMeta,
        last_t: f64,
        prompt: String,
        rows: Vec<nugget_lib::store::UtteranceRow>,
    }

    let mut planned: Vec<Planned> = Vec::new();
    let mut skipped: Vec<(String, String)> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for (sid, labels) in by_session {
        let meta = match session_meta(&conn, &sid) {
            Ok(m) => m,
            Err(e) => {
                skipped.push((id8(&sid), format!("session row unavailable: {e:#}")));
                continue;
            }
        };
        if meta.is_practice {
            skipped.push((id8(&sid), "practice session — not replayable".to_string()));
            continue;
        }
        let prompt = match resolve_prompt(&meta.mode, &modes) {
            Ok(p) => p,
            Err(e) => {
                skipped.push((id8(&sid), format!("mode unresolvable: {e}")));
                continue;
            }
        };
        if let Some(label) = &meta.auto_coach_label {
            notes.push(format!(
                "`{}` was live auto-coach-swapped (\"{label}\") — replaying its ORIGINAL mode `{}` diverges from what actually coached the call",
                id8(&sid),
                meta.mode,
            ));
        }
        let rows = corpus::load_utterances(&conn, &sid)?;
        if rows.is_empty() {
            skipped.push((id8(&sid), "no finalized utterances".to_string()));
            continue;
        }
        let last_t = rows.iter().map(|r| r.t_end).fold(0.0f64, f64::max);
        planned.push(Planned {
            sid,
            labels,
            meta,
            last_t,
            prompt,
            rows,
        });
    }
    if planned.is_empty() {
        anyhow::bail!("every labeled session was skipped — nothing to replay");
    }

    if cfg.dry_run {
        println!("nugget-eval DRY RUN — Study 4 replay, no API calls will be made\n");
        let mut total = 0usize;
        for p in &planned {
            let ticks = crate::study2::count_ticks(&p.rows).await;
            total += ticks;
            println!(
                "  {}  {:<40} mode={:<12} ~{} tick call(s)",
                id8(&p.sid),
                short(&p.meta.title, 40),
                p.meta.mode,
                ticks,
            );
        }
        println!("\n~{total} coach tick call(s) total (1 API call each)");
        return Ok(());
    }

    let api_key = std::env::var("ANTHROPIC_API_KEY").map_err(|_| {
        anyhow::anyhow!(
            "ANTHROPIC_API_KEY is not set. Study 4 replay calls the Anthropic API \
             directly; export the key, or use --baseline / --dry-run."
        )
    })?;
    let client = AnthropicClient::new(api_key, cfg.concurrency)?;

    let client_ref = &client;
    let model = cfg.model.as_str();
    let futs = planned.into_iter().map(|p| async move {
        eprintln!(
            "  [study4] replaying {} \"{}\" (mode {}, {} labels)…",
            id8(&p.sid),
            p.meta.title,
            p.meta.mode,
            p.labels.len(),
        );
        let errors = std::sync::atomic::AtomicUsize::new(0);
        let prompt = p.prompt.clone();
        let nudges = drive_replay(to_utterances(&p.rows), |tick| {
            let errors = &errors;
            let prompt = prompt.clone();
            async move {
                match client_ref
                    .complete(model, &prompt, &tick.user_prompt, COACH_MAX_TOKENS)
                    .await
                {
                    Ok(res) => parse_nudge_text(&res.text),
                    Err(e) => {
                        errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        eprintln!("  [study4] replay tick failed: {e:#}");
                        None
                    }
                }
            }
        })
        .await;
        let fired: Vec<Fired> = nudges
            .into_iter()
            .map(|n| Fired {
                kind: "nudge".to_string(),
                db_id: None,
                t_anchor: n.t_anchor,
                rule: n.rule,
                text: n.text,
            })
            .collect();
        let matches = match_fuzzy(&fired, &p.labels);
        SessionResult {
            session_id: p.sid,
            title: p.meta.title,
            mode: p.meta.mode,
            last_t: p.last_t,
            labels: p.labels,
            fired,
            matches,
            tick_errors: errors.load(std::sync::atomic::Ordering::Relaxed),
        }
    });
    let sessions = futures::future::join_all(futs).await;

    let out = Study4Output {
        mode: RunMode::Replay,
        db_note: cfg.db.display().to_string(),
        labels_note: cfg.labels.display().to_string(),
        model: Some(cfg.model.clone()),
        sessions,
        skipped,
        unresolved_labels,
        notes,
        usage: client.usage_totals(),
    };
    write_outputs(cfg, &out)
}

// ── Output ───────────────────────────────────────────────────────────

fn write_outputs(cfg: &S4Config, out: &Study4Output) -> Result<()> {
    std::fs::create_dir_all(&cfg.out)
        .with_context(|| format!("create out dir {}", cfg.out.display()))?;
    let report_path = cfg.out.join("study4_report.md");
    crate::report::write_study4_report(&report_path, out)?;
    let csv_path = cfg.out.join("study4.csv");
    let n = crate::report::write_study4_csv(&csv_path, out)?;

    // Console summary — the rating distribution is the headline for the
    // baseline sanity check.
    let combined = split_stats(&out.sessions, None);
    let total: usize = combined.r.iter().map(|b| b.total).sum();
    println!(
        "\nstudy 4 ({}) — {} session(s), {} fired item(s), {} label(s) in scope ({} unresolved kept aside)",
        out.mode.as_str(),
        out.sessions.len(),
        out.sessions.iter().map(|s| s.fired.len()).sum::<usize>(),
        total,
        out.unresolved_labels,
    );
    for (i, b) in combined.r.iter().enumerate() {
        if b.total == 0 {
            continue;
        }
        println!(
            "  rating {}: {:>3} label(s) ({:>4.1}%) — {} matched",
            i + 1,
            b.total,
            b.total as f64 * 100.0 / total.max(1) as f64,
            b.matched,
        );
    }
    for (sid, reason) in &out.skipped {
        println!("  skipped `{sid}`: {reason}");
    }
    if out.mode == RunMode::Replay {
        let (calls, tin, tout, retries) = out.usage;
        println!("  API: {calls} call(s), {tin} in / {tout} out tokens, {retries} retried");
    }
    println!("report: {}", report_path.display());
    println!("csv:    {} ({n} fired row(s))", csv_path.display());
    Ok(())
}

// ── Tests ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // — similarity util —

    #[test]
    fn similarity_identical_is_one() {
        assert_eq!(text_similarity("Stop pitching now", "stop pitching now"), 1.0);
    }

    #[test]
    fn similarity_disjoint_is_zero() {
        assert_eq!(text_similarity("alpha beta", "gamma delta"), 0.0);
    }

    #[test]
    fn similarity_empty_is_zero() {
        assert_eq!(text_similarity("", ""), 0.0);
        assert_eq!(text_similarity("something", ""), 0.0);
    }

    #[test]
    fn similarity_near_paraphrase_clears_threshold() {
        let sim = text_similarity(
            "Ask about the budget for this project",
            "Ask about the budget for the project",
        );
        assert!(sim >= SIM_THRESHOLD, "sim {sim}");
    }

    #[test]
    fn similarity_takes_max_of_token_and_trigram() {
        // Token-set overlap is weak (word forms differ) but char trigrams
        // catch the shared stems — max must win.
        let a = "pinpointing budgets";
        let b = "pinpoint budget";
        let tok = set_jaccard(&token_set(a), &token_set(b));
        let tri = set_jaccard(&trigram_set(a), &trigram_set(b));
        assert!(tok < tri, "expected trigram > token ({tok} vs {tri})");
        assert_eq!(text_similarity(a, b), tri.max(tok));
    }

    #[test]
    fn snippet_verbatim_fragment_scores_one() {
        let s = snippet_score(
            "pin down follow-up date",
            "Pin down a follow-up date with the prospect before you hang up",
            "",
        );
        assert!(s >= 0.99, "score {s}");
    }

    #[test]
    fn snippet_falls_back_to_evidence_quote() {
        let s = snippet_score(
            "we already use a spreadsheet",
            "Dig into their current workflow",
            "we already use a spreadsheet for that",
        );
        assert!(s >= JOIN_SIM_THRESHOLD, "score {s}");
    }

    // — rule normalizer —

    #[test]
    fn rule_id_token_wins() {
        assert_eq!(normalize_rule("VC-09: traction inflation"), "vc-09");
        assert_eq!(normalize_rule("GEN-05 wind-down"), "gen-05");
        assert_eq!(normalize_rule("nug-01"), "nug-01");
        assert_eq!(normalize_rule("PF-03 (late variant)"), "pf-03");
    }

    #[test]
    fn rule_strips_parenthetical_and_variant() {
        assert_eq!(normalize_rule("Pitching (mid-call)"), "pitching");
        assert_eq!(normalize_rule("dig deeper variant"), "dig deeper");
        assert_eq!(normalize_rule("  Dig   Deeper  "), "dig deeper");
    }

    #[test]
    fn rule_plain_words_are_not_ids() {
        assert_eq!(normalize_rule("wind-down"), "wind-down");
        assert_eq!(normalize_rule("follow-up ask"), "follow-up ask");
    }

    // — label loader —

    #[test]
    fn label_loader_reads_resolved_and_unresolved() {
        let json = r#"{
          "generated_from": ["silver-seed.json", "gold-seed.json"],
          "items": [
            { "kind": "nudge", "db_id": 438, "session_id": "abc-full-id", "rule": "pitching",
              "text": "Stop pitching", "evidence_quote": "q", "t_anchor": 123.4,
              "rating": 2, "source": "silver", "resolved": true },
            { "kind": "any", "session": "ontollo", "text_snippet": "who buys this",
              "rating": 4, "source": "gold", "resolved": false, "machine": "jean" }
          ]
        }"#;
        let dir = std::env::temp_dir().join(format!("nugget-eval-s4-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("labels-test.json");
        std::fs::write(&path, json).unwrap();

        let merged = load_labels(&path).unwrap();
        assert_eq!(merged.items.len(), 2);
        let resolved = resolved_labels(&merged);
        assert_eq!(resolved.len(), 1);
        let l = &resolved[0];
        assert_eq!(l.db_id, 438);
        assert_eq!(l.session_id, "abc-full-id");
        assert_eq!(l.rule, "pitching");
        assert_eq!(l.rating, 2);
        assert_eq!(l.source, "silver");
        assert!((l.t_anchor - 123.4).abs() < 1e-9);
        std::fs::remove_file(&path).ok();
    }

    // — matcher —

    fn label(idx_text: &str, rule: &str, t: f64, rating: u8, source: &str) -> ResolvedLabel {
        ResolvedLabel {
            kind: "nudge".to_string(),
            db_id: 1000 + t as i64,
            session_id: "s".to_string(),
            rule: rule.to_string(),
            text: idx_text.to_string(),
            t_anchor: t,
            rating,
            source: source.to_string(),
        }
    }

    fn fired(text: &str, rule: &str, t: f64) -> Fired {
        Fired {
            kind: "nudge".to_string(),
            db_id: None,
            t_anchor: t,
            rule: rule.to_string(),
            text: text.to_string(),
        }
    }

    #[test]
    fn fuzzy_two_fired_near_one_label_only_best_matches() {
        let labels = vec![label("ask about the budget", "vc-09", 100.0, 4, "silver")];
        let f = vec![
            fired("ask about a budget", "other-rule", 95.0),
            fired("ask about the budget", "other-rule", 105.0),
        ];
        let m = match_fuzzy(&f, &labels);
        assert!(m[0].is_none(), "worse-sim fired must lose the label");
        let hit = m[1].expect("exact-text fired matches");
        assert_eq!(hit.label_idx, 0);
        assert!((hit.similarity - 1.0).abs() < 1e-9);
    }

    #[test]
    fn fuzzy_one_fired_near_two_labels_picks_best_sim() {
        let labels = vec![
            label("pin down a specific date", "a", 100.0, 2, "gold"),
            label("ask who owns the budget", "b", 100.0, 4, "silver"),
        ];
        let f = vec![fired("ask who owns the budget", "c", 110.0)];
        let m = match_fuzzy(&f, &labels);
        assert_eq!(m[0].unwrap().label_idx, 1);
    }

    #[test]
    fn fuzzy_outside_time_window_never_matches() {
        let labels = vec![label("ask about the budget", "vc-09", 100.0, 4, "silver")];
        let f = vec![fired("ask about the budget", "vc-09", 146.0)];
        let m = match_fuzzy(&f, &labels);
        assert!(m[0].is_none());
    }

    #[test]
    fn fuzzy_rule_equality_matches_despite_dissimilar_text() {
        let labels = vec![label("completely different phrasing here", "VC-09: x", 100.0, 4, "silver")];
        let f = vec![fired("unrelated words entirely", "vc-09 (variant)", 120.0)];
        let m = match_fuzzy(&f, &labels);
        let hit = m[0].expect("normalized rule ids are equal");
        assert_eq!(hit.label_idx, 0);
        assert!(hit.similarity < SIM_THRESHOLD);
    }

    #[test]
    fn fuzzy_empty_rules_do_not_count_as_equal() {
        let labels = vec![label("alpha beta gamma", "", 100.0, 4, "silver")];
        let f = vec![fired("delta epsilon zeta", "", 100.0)];
        let m = match_fuzzy(&f, &labels);
        assert!(m[0].is_none());
    }

    #[test]
    fn db_id_matching_requires_kind() {
        let mut card_label = label("card text", "verify", 10.0, 2, "silver");
        card_label.kind = "card".to_string();
        card_label.db_id = 169;
        let mut nudge_label = label("nudge text", "pitching", 20.0, 4, "silver");
        nudge_label.db_id = 169;
        let labels = vec![card_label, nudge_label];
        let f = vec![Fired {
            kind: "nudge".to_string(),
            db_id: Some(169),
            t_anchor: 20.0,
            rule: "pitching".to_string(),
            text: "nudge text".to_string(),
        }];
        let m = match_by_db_id(&f, &labels);
        assert_eq!(m[0].unwrap().label_idx, 1, "must match the nudge row, not the card");
    }

    // — scorer —

    #[test]
    fn split_stats_counts_ratings_and_matches() {
        let labels = vec![
            label("l1", "a", 10.0, 1, "gold"),
            label("l2", "b", 20.0, 2, "silver"),
            label("l3", "c", 30.0, 4, "silver"),
            label("l4", "d", 40.0, 4, "gold"),
            label("l5", "e", 50.0, 5, "silver"),
        ];
        let f = vec![fired("l1", "a", 10.0), fired("l3", "c", 30.0), fired("new one", "z", 90.0)];
        let matches = match_fuzzy(&f, &labels);
        let session = SessionResult {
            session_id: "s".to_string(),
            title: "t".to_string(),
            mode: "discovery".to_string(),
            last_t: 600.0,
            labels,
            fired: f,
            matches,
            tick_errors: 0,
        };
        let combined = split_stats(std::slice::from_ref(&session), None);
        assert_eq!(combined.r[0].total, 1);
        assert_eq!(combined.r[0].matched, 1);
        assert_eq!(combined.r[1].total, 1);
        assert_eq!(combined.r[1].matched, 0);
        assert_eq!(combined.r[3].total, 2);
        assert_eq!(combined.r[3].matched, 1);
        assert_eq!(combined.r[4].total, 1);
        assert_eq!(combined.noise().total, 3);
        assert_eq!(combined.noise().matched, 1);

        let gold = split_stats(std::slice::from_ref(&session), Some("gold"));
        assert_eq!(gold.r[0].total, 1);
        assert_eq!(gold.r[3].total, 1);
        assert_eq!(gold.r[3].matched, 0);

        // New-item count: the third fired matched nothing.
        let new = session.matches.iter().filter(|m| m.is_none()).count();
        assert_eq!(new, 1);
    }
}
