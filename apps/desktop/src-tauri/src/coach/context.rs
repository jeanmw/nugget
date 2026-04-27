//! Session context summarization.
//!
//! Runs once at session start when the session has prospect/call attachments.
//! Generates a focused summary via a single Haiku call and persists it to
//! `sessions.live_context_summary`. The live coach and guidance loops receive
//! the summary string (not the raw documents) so cost and latency stay flat
//! across the session regardless of attachment size.

use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use secrecy::{ExposeSecret, SecretString};
use std::path::Path;
use std::sync::Arc;

use crate::store::Store;

const ANTHROPIC_API_URL: &str = "https://api.anthropic.com/v1/messages";
const SUMMARY_MODEL: &str = "claude-haiku-4-5";

/// Soft cap on raw text-file bytes fed into the summarization call.
/// PDFs are exempt — Haiku processes them natively as document blocks up to
/// 32 MB / 100 pages. Text at ~4 bytes/token: 200 KB ≈ 50K tokens.
const MAX_SUMMARY_TEXT_BYTES: usize = 200 * 1024;

const SUMMARY_SYSTEM_PROMPT: &str = "You're preparing context for a real-time AI coach that will assist a founder during a customer discovery call. Read the materials below and extract only what helps the coach watch for relevant signals during the conversation.

Output exactly these sections, in plain prose, no markdown formatting:

PROSPECT: Who they are, role, company, what they likely care about. 2–3 sentences.

CALL CONTEXT: What this call is about, what hypothesis is being tested, what the founder is trying to learn. 2–3 sentences.

KEY TERMS: Specific terminology, products, people, or concepts likely to come up that the coach should recognize. Comma-separated list.

WATCH FOR: 3–5 specific things the coach should listen for given this context (e.g., \"vague claims about budget authority\", \"mentions of their current vendor X\", \"framing of the problem as someone else's\"). One per line, prefixed with a dash.

Keep it tight. Skip sections that have nothing to add given the input. If the input is sparse, the output should be sparse — do not invent context.";

pub struct AttachedDocument {
    pub name: String,
    pub mime_type: String,
    pub data: Vec<u8>,
}

pub struct SessionContextBundle {
    pub prospect_notes: String,
    pub call_notes: String,
    pub prospect_files: Vec<AttachedDocument>,
    pub call_files: Vec<AttachedDocument>,
    pub prospect_urls: Vec<String>,
    pub call_urls: Vec<String>,
}

impl SessionContextBundle {
    pub fn is_empty(&self) -> bool {
        self.prospect_notes.is_empty()
            && self.call_notes.is_empty()
            && self.prospect_files.is_empty()
            && self.call_files.is_empty()
            && self.prospect_urls.is_empty()
            && self.call_urls.is_empty()
    }
}

/// Load session context from a `SessionDetail`, reading file bytes from disk.
/// Called inside a `spawn_blocking` closure since both the DB read and file
/// I/O are synchronous.
pub fn load_session_context(
    session_detail: &crate::store::SessionDetail,
    app_data_dir: &Path,
) -> SessionContextBundle {
    let prospect_notes = session_detail
        .prospect_context
        .clone()
        .unwrap_or_default()
        .trim()
        .to_string();
    let call_notes = session_detail
        .call_context
        .clone()
        .unwrap_or_default()
        .trim()
        .to_string();

    let mut prospect_files = Vec::new();
    let mut call_files = Vec::new();
    let mut prospect_urls = Vec::new();
    let mut call_urls = Vec::new();

    for att in &session_detail.prospect_attachments {
        if att.kind == "url" {
            if let Some(url) = &att.url {
                prospect_urls.push(url.clone());
            }
        } else if att.kind == "file" {
            if let Some(rel) = &att.data_path {
                let full = app_data_dir.join("session_attachments").join(rel);
                match std::fs::read(&full) {
                    Ok(data) => prospect_files.push(AttachedDocument {
                        name: att.name.clone(),
                        mime_type: att.mime_type.clone(),
                        data,
                    }),
                    Err(e) => tracing::warn!(path = %full.display(), "could not read prospect attachment: {e}"),
                }
            }
        }
    }

    for att in &session_detail.call_attachments {
        if att.kind == "url" {
            if let Some(url) = &att.url {
                call_urls.push(url.clone());
            }
        } else if att.kind == "file" {
            if let Some(rel) = &att.data_path {
                let full = app_data_dir.join("session_attachments").join(rel);
                match std::fs::read(&full) {
                    Ok(data) => call_files.push(AttachedDocument {
                        name: att.name.clone(),
                        mime_type: att.mime_type.clone(),
                        data,
                    }),
                    Err(e) => tracing::warn!(path = %full.display(), "could not read call attachment: {e}"),
                }
            }
        }
    }

    SessionContextBundle {
        prospect_notes,
        call_notes,
        prospect_files,
        call_files,
        prospect_urls,
        call_urls,
    }
}


/// Call Haiku once with the full SessionContextBundle and return the
/// structured summary string. The caller is responsible for persisting it.
pub async fn generate_live_context_summary(
    bundle: &SessionContextBundle,
    api_key: &SecretString,
) -> Result<String> {
    let mut content_blocks: Vec<serde_json::Value> = Vec::new();

    // Build the text block: notes + URLs
    let mut text_parts = String::new();

    if !bundle.prospect_notes.is_empty() {
        text_parts.push_str("## Prospect Notes\n");
        text_parts.push_str(&bundle.prospect_notes);
        text_parts.push_str("\n\n");
    }
    for url in &bundle.prospect_urls {
        text_parts.push_str("## Prospect URL\n");
        text_parts.push_str(url);
        text_parts.push_str("\n\n");
    }
    if !bundle.call_notes.is_empty() {
        text_parts.push_str("## Call Context Notes\n");
        text_parts.push_str(&bundle.call_notes);
        text_parts.push_str("\n\n");
    }
    for url in &bundle.call_urls {
        text_parts.push_str("## Call URL\n");
        text_parts.push_str(url);
        text_parts.push_str("\n\n");
    }

    if !text_parts.is_empty() {
        content_blocks.push(serde_json::json!({
            "type": "text",
            "text": text_parts.trim()
        }));
    }

    // Soft cap on text-file bytes only. PDFs are exempt: Haiku processes them
    // natively as document blocks at full fidelity up to 32 MB / 100 pages.
    // If the combined text-file bytes exceed ~50K tokens (200 KB), truncate
    // the single largest text file to bring the total under the cap.
    let is_text_file = |f: &AttachedDocument| {
        f.mime_type.starts_with("text/") || f.mime_type == "application/json"
    };
    let total_text_bytes: usize = bundle
        .prospect_files
        .iter()
        .chain(bundle.call_files.iter())
        .filter(|f| is_text_file(f))
        .map(|f| f.data.len())
        .sum();
    let truncate: Option<(&str, usize)> = if total_text_bytes > MAX_SUMMARY_TEXT_BYTES {
        bundle
            .prospect_files
            .iter()
            .chain(bundle.call_files.iter())
            .filter(|f| is_text_file(f))
            .max_by_key(|f| f.data.len())
            .map(|largest| {
                let keep = largest
                    .data
                    .len()
                    .saturating_sub(total_text_bytes - MAX_SUMMARY_TEXT_BYTES);
                tracing::warn!(
                    file = %largest.name,
                    original_bytes = largest.data.len(),
                    truncated_bytes = keep,
                    "summary text file truncated to stay within ~50K token budget"
                );
                (largest.name.as_str(), keep)
            })
    } else {
        None
    };

    // Add file documents. PDFs always full-size; text files respect the cap.
    for file in &bundle.prospect_files {
        let cap = truncate
            .filter(|(name, _)| *name == file.name)
            .map(|(_, n)| n);
        add_file_block(&mut content_blocks, file, "Prospect document", cap);
    }
    for file in &bundle.call_files {
        let cap = truncate
            .filter(|(name, _)| *name == file.name)
            .map(|(_, n)| n);
        add_file_block(&mut content_blocks, file, "Call context document", cap);
    }

    // Final instruction
    content_blocks.push(serde_json::json!({
        "type": "text",
        "text": "Now generate the coaching context summary."
    }));

    let body = serde_json::json!({
        "model": SUMMARY_MODEL,
        "max_tokens": 1200,
        "system": SUMMARY_SYSTEM_PROMPT,
        "messages": [{ "role": "user", "content": content_blocks }]
    });

    let client = reqwest::Client::new();
    let resp = client
        .post(ANTHROPIC_API_URL)
        .header("x-api-key", api_key.expose_secret())
        .header("anthropic-version", "2023-06-01")
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .context("anthropic summary request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("Anthropic API error {status}: {text}");
    }

    let resp_json: serde_json::Value = resp.json().await.context("failed to parse summary response")?;
    let summary = resp_json
        .get("content")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|block| block.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    Ok(summary)
}

/// `max_text_bytes`: when `Some(n)`, text-file content is truncated to the
/// first `n` bytes at a valid UTF-8 boundary. PDFs ignore this parameter —
/// they are always sent at full size as native document blocks.
fn add_file_block(
    blocks: &mut Vec<serde_json::Value>,
    file: &AttachedDocument,
    label: &str,
    max_text_bytes: Option<usize>,
) {
    if file.mime_type == "application/pdf" {
        let b64 = STANDARD.encode(&file.data);
        blocks.push(serde_json::json!({
            "type": "document",
            "source": {
                "type": "base64",
                "media_type": "application/pdf",
                "data": b64
            },
            "title": format!("{}: {}", label, file.name)
        }));
    } else if file.mime_type.starts_with("text/") || file.mime_type == "application/json" {
        let data = match max_text_bytes {
            Some(n) => utf8_boundary(&file.data, n),
            None => &file.data,
        };
        if let Ok(text) = std::str::from_utf8(data) {
            blocks.push(serde_json::json!({
                "type": "text",
                "text": format!("## {} — {}\n{}", label, file.name, text)
            }));
        }
    }
    // Other binary types (images, etc.) are silently skipped.
}

/// Truncate `data` to at most `max_bytes`, backing off to the last valid UTF-8
/// character boundary so `std::str::from_utf8` never fails on the result.
fn utf8_boundary(data: &[u8], max_bytes: usize) -> &[u8] {
    if data.len() <= max_bytes {
        return data;
    }
    let slice = &data[..max_bytes];
    match std::str::from_utf8(slice) {
        Ok(_) => slice,
        Err(e) => &data[..e.valid_up_to()],
    }
}

/// Orchestrate: load context from DB, generate summary if context exists,
/// persist to DB, and return the summary. Returns `None` on any failure or
/// when the session has no context. Non-blocking relative to recording start
/// — callers wrap this in `tokio::time::timeout`.
pub async fn maybe_summarize_and_save(
    session_id: String,
    db: Arc<Store>,
    api_key: SecretString,
    app_data_dir: std::path::PathBuf,
) -> Option<String> {
    tracing::info!(session_id = %session_id, "live context summarization: starting");

    let sid = session_id.clone();
    let db_for_load = Arc::clone(&db);
    let data_dir = app_data_dir.clone();

    // Load session data + build bundle on a blocking thread.
    let bundle_result = tokio::task::spawn_blocking(move || {
        let session_data = db_for_load.get_session_with_data(&sid)?;
        let bundle = load_session_context(&session_data, &data_dir);
        Ok::<_, anyhow::Error>(bundle)
    })
    .await;

    let bundle = match bundle_result {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => {
            tracing::warn!(session_id = %session_id, "failed to load session context for summary: {e}");
            return None;
        }
        Err(e) => {
            tracing::warn!(session_id = %session_id, "spawn_blocking panicked loading context: {e}");
            return None;
        }
    };

    tracing::info!(
        session_id = %session_id,
        prospect_files = %bundle.prospect_files.len(),
        call_files = %bundle.call_files.len(),
        prospect_url_count = %bundle.prospect_urls.len(),
        call_url_count = %bundle.call_urls.len(),
        prospect_notes_chars = %bundle.prospect_notes.len(),
        call_notes_chars = %bundle.call_notes.len(),
        "live context summarization: input loaded"
    );

    if bundle.is_empty() {
        tracing::info!(session_id = %session_id, "live context summarization: skipped, no context");
        return None;
    }

    let t0 = std::time::Instant::now();
    let summary_result = generate_live_context_summary(&bundle, &api_key).await;
    let elapsed_ms = t0.elapsed().as_millis();

    let summary = match summary_result {
        Ok(s) if !s.is_empty() => {
            tracing::info!(
                session_id = %session_id,
                summary_chars = %s.len(),
                elapsed_ms = %elapsed_ms,
                "live context summarization: succeeded"
            );
            s
        }
        Ok(_) => {
            tracing::debug!(session_id = %session_id, elapsed_ms = %elapsed_ms, "summary returned empty");
            return None;
        }
        Err(e) => {
            tracing::warn!(
                session_id = %session_id,
                error = %e,
                elapsed_ms = %elapsed_ms,
                "live context summarization: API error"
            );
            return None;
        }
    };

    // Persist.
    let db_for_save = Arc::clone(&db);
    let sid2 = session_id.clone();
    let summary_for_db = summary.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || {
        db_for_save.set_live_context_summary(&sid2, &summary_for_db)
    })
    .await
    {
        tracing::warn!(session_id = %session_id, "failed to persist context summary: {e:?}");
    }

    tracing::info!(session_id = %session_id, "live context summarization: persisted to DB");
    Some(summary)
}
