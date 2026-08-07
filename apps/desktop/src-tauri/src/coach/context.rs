//! Session context summarization.
//!
//! Runs once at session start when the session has prospect/call attachments.
//! Generates a focused summary via a single Haiku call and persists it to
//! `sessions.live_context_summary`. The live coach and guidance loops receive
//! the summary string (not the raw documents) so cost and latency stay flat
//! across the session regardless of attachment size.

use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::path::Path;
use std::sync::Arc;

use crate::backend;
use crate::store::Store;

const SUMMARY_MODEL: &str = "claude-haiku-4-5";

/// Soft cap on raw text-file bytes fed into the summarization call.
/// PDFs are exempt — Haiku processes them natively as document blocks up to
/// 32 MB / 100 pages. Text at ~4 bytes/token: 200 KB ≈ 50K tokens.
const MAX_SUMMARY_TEXT_BYTES: usize = 200 * 1024;

const DISCOVERY_SUMMARY_SYSTEM_PROMPT: &str = "You're preparing context for a real-time AI coach that will assist a founder during a customer discovery call. Read the materials below and extract only what helps the coach watch for relevant signals during the conversation.

Output exactly these sections, in plain prose, no markdown formatting:

PROSPECT: Who they are, role, company, what they likely care about. 2–3 sentences.

CALL CONTEXT: What this call is about, what hypothesis is being tested, what the founder is trying to learn. 2–3 sentences.

KEY TERMS: Specific terminology, products, people, or concepts likely to come up that the coach should recognize. Comma-separated list.

WATCH FOR: 3–5 specific things the coach should listen for given this context (e.g., \"vague claims about budget authority\", \"mentions of their current vendor X\", \"framing of the problem as someone else's\"). One per line, prefixed with a dash.

Keep it tight. Skip sections that have nothing to add given the input. If the input is sparse, the output should be sparse — do not invent context.";

const SALES_SUMMARY_SYSTEM_PROMPT: &str = "You're preparing context for a real-time AI coach that will assist a founder during their first commercial sales conversation with a prospect. Read the materials below and extract only what helps the coach watch for relevant signals during the conversation.

Output exactly these sections, in plain prose, no markdown formatting:

PROSPECT: Who they are, role, company, what they likely care about. 2–3 sentences.

CALL CONTEXT: What this call is about, what the founder wants to learn, what outcome they're aiming for. 2–3 sentences.

KEY TERMS: Specific terminology, products, people, or concepts likely to come up that the coach should recognize. Comma-separated list.

WATCH FOR: 3–5 specific things the coach should listen for given this context (e.g., \"vague claims about budget authority\", \"mentions of their current vendor X\", \"framing of the problem as someone else's\"). One per line, prefixed with a dash.

KNOWN COMMERCIAL CONTEXT: Budget, procurement, decision process, timeline, or competitive landscape signals that are EXPLICITLY STATED in the source materials. Extract only what is directly written — never infer commercial context from the prospect's role, company size, industry, or title. If no commercial context is explicitly stated in the materials, write \"None stated in pre-call materials.\" Do not guess.

Keep it tight. Skip sections that have nothing to add given the input. If the input is sparse, the output should be sparse — do not invent context.";

const FUNDRAISING_SUMMARY_SYSTEM_PROMPT: &str = "You're preparing context for a real-time AI coach that will assist a founder during a pre-seed or seed pitch meeting with an investor. Read the materials below and extract only what helps the coach watch for relevant signals during the conversation.

Output exactly these sections, in plain prose, no markdown formatting:

PROSPECT: Who the investor is — name, firm, role, investment stage focus, sectors of interest. 2–3 sentences.

CALL CONTEXT: What this meeting is about, what the founder is raising, what outcome they're aiming for (e.g., follow-up meeting, partner introduction, term sheet). 2–3 sentences.

KEY TERMS: Specific terminology, products, people, metrics, or concepts likely to come up that the coach should recognize. Comma-separated list.

WATCH FOR: 3–5 specific things the coach should listen for given this context (e.g., \"investor probing unit economics without prior context\", \"questions about competitive moat\", \"signals of portfolio conflict\"). One per line, prefixed with a dash.

KNOWN INVESTOR CONTEXT: Investment thesis, portfolio companies, recent public writing or talks, check size range, or decision process signals that are EXPLICITLY STATED in the source materials. Extract only what is directly written. Do not infer investor preferences from firm name or fund stage. Do not assume typical check size. If source materials include public writing, extract specific quotes. If no investor context is explicitly stated in the materials, write \"None stated in pre-call materials.\" Do not guess.

Keep it tight. Skip sections that have nothing to add given the input. If the input is sparse, the output should be sparse — do not invent context.";

pub struct AttachedDocument {
    pub name: String,
    pub mime_type: String,
    pub data: Vec<u8>,
}

/// An attached link. `extract` is the backend's `call_context` extraction of
/// the page (entities, their own claims labelled as claims, what the page
/// does NOT say) when ingestion succeeded; `None` when it failed, hasn't
/// landed yet, or the page carried nothing usable.
pub struct AttachedUrl {
    pub url: String,
    pub extract: Option<String>,
}

pub struct SessionContextBundle {
    pub prospect_notes: String,
    pub call_notes: String,
    pub files: Vec<AttachedDocument>,
    pub urls: Vec<AttachedUrl>,
}

impl SessionContextBundle {
    pub fn is_empty(&self) -> bool {
        self.prospect_notes.is_empty()
            && self.call_notes.is_empty()
            && self.files.is_empty()
            && self.urls.is_empty()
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

    let mut files = Vec::new();
    let mut urls = Vec::new();

    for att in &session_detail.attachments {
        if att.kind == "url" {
            if let Some(url) = &att.url {
                urls.push(AttachedUrl {
                    url: url.clone(),
                    extract: att
                        .summary
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                });
            }
        } else if att.kind == "file" {
            if let Some(rel) = &att.data_path {
                let full = app_data_dir.join("session_attachments").join(rel);
                match std::fs::read(&full) {
                    Ok(data) => files.push(AttachedDocument {
                        name: att.name.clone(),
                        mime_type: att.mime_type.clone(),
                        data,
                    }),
                    Err(e) => {
                        tracing::warn!(path = %full.display(), "could not read attachment: {e}")
                    }
                }
            }
        }
    }

    SessionContextBundle {
        prospect_notes,
        call_notes,
        files,
        urls,
    }
}

/// Assemble the notes + links half of the summarizer's user prompt. Pure and
/// separate from the network call so the URL-block rules below stay testable
/// — they are the part that carries the methodology through the second pass.
fn build_text_input(bundle: &SessionContextBundle) -> String {
    let mut text_parts = String::new();

    if !bundle.prospect_notes.is_empty() {
        text_parts.push_str("## About the prospect\n");
        text_parts.push_str(&bundle.prospect_notes);
        text_parts.push_str("\n\n");
    }
    if !bundle.call_notes.is_empty() {
        text_parts.push_str("## Context for this call\n");
        text_parts.push_str(&bundle.call_notes);
        text_parts.push_str("\n\n");
    }
    for link in &bundle.urls {
        match &link.extract {
            // The extraction already labels its own sections (WHO THEY ARE
            // / THEY CLAIM / NOT STATED). Those labels are load-bearing
            // through this second pass — they're what stops a marketing
            // claim arriving at the coach as established fact.
            Some(extract) => {
                text_parts.push_str(&format!("## Attached page: {}\n", link.url));
                text_parts.push_str(extract);
                text_parts.push_str("\n\n");
            }
            // Nothing was extracted. Send the bare URL as before, but say
            // so — otherwise the summarizer treats a URL it cannot open as
            // material it should reason from, and invents the company.
            None => {
                text_parts.push_str(&format!(
                    "## Attached URL (page content unavailable — do not infer anything about it)\n{}\n\n",
                    link.url
                ));
            }
        }
    }
    text_parts
}

/// Call Haiku once with the full SessionContextBundle and return the
/// structured summary string. The caller is responsible for persisting it.
pub async fn generate_live_context_summary(
    bundle: &SessionContextBundle,
    install_id: &str,
    mode: &str,
) -> Result<String> {
    let mut content_blocks: Vec<serde_json::Value> = Vec::new();
    let text_parts = build_text_input(bundle);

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
        .files
        .iter()
        .filter(|f| is_text_file(f))
        .map(|f| f.data.len())
        .sum();
    let truncate: Option<(&str, usize)> = if total_text_bytes > MAX_SUMMARY_TEXT_BYTES {
        bundle
            .files
            .iter()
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
    for file in &bundle.files {
        let cap = truncate
            .filter(|(name, _)| *name == file.name)
            .map(|(_, n)| n);
        add_file_block(&mut content_blocks, file, "Context document", cap);
    }

    // Final instruction
    content_blocks.push(serde_json::json!({
        "type": "text",
        "text": "Now generate the coaching context summary."
    }));

    let system_prompt = match mode {
        "sales" => SALES_SUMMARY_SYSTEM_PROMPT,
        "fundraising" => FUNDRAISING_SUMMARY_SYSTEM_PROMPT,
        _ => DISCOVERY_SUMMARY_SYSTEM_PROMPT,
    };

    let body = serde_json::json!({
        "model": SUMMARY_MODEL,
        "max_tokens": 1200,
        "system": system_prompt,
        "messages": [{ "role": "user", "content": content_blocks }]
    });

    let client = reqwest::Client::new();
    let resp = backend::proxy_post(&client, "anthropic", install_id)?
        .json(&body)
        .send()
        .await
        .context("anthropic summary request failed")?;

    if !resp.status().is_success() {
        let status = resp.status();
        backend::clear_auth_on_unauthorized(status);
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("Anthropic API error {status}: {text}");
    }

    let resp_json: serde_json::Value = resp
        .json()
        .await
        .context("failed to parse summary response")?;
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
    install_id: String,
    app_data_dir: std::path::PathBuf,
    mode: &str,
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
        file_count = %bundle.files.len(),
        url_count = %bundle.urls.len(),
        prospect_notes_chars = %bundle.prospect_notes.len(),
        call_notes_chars = %bundle.call_notes.len(),
        "live context summarization: input loaded"
    );

    if bundle.is_empty() {
        tracing::info!(session_id = %session_id, "live context summarization: skipped, no context");
        return None;
    }

    let t0 = std::time::Instant::now();
    let summary_result = generate_live_context_summary(&bundle, &install_id, mode).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(urls: Vec<AttachedUrl>) -> SessionContextBundle {
        SessionContextBundle {
            prospect_notes: String::new(),
            call_notes: String::new(),
            files: vec![],
            urls,
        }
    }

    #[test]
    fn an_extracted_page_reaches_the_summarizer_verbatim() {
        // The extraction's own labels must survive into the prompt — they
        // are what keep "they claim X" from becoming "X" after this pass.
        let extract = "WHO THEY ARE (their own framing): Acme sells ops automation.\n\nTHEY CLAIM (assertions from their own site, not verified):\n- Teams save 10 hours a week";
        let out = build_text_input(&bundle(vec![AttachedUrl {
            url: "https://acme.com".into(),
            extract: Some(extract.into()),
        }]));
        assert!(out.contains("## Attached page: https://acme.com"), "{out}");
        assert!(out.contains("THEY CLAIM"), "{out}");
        assert!(out.contains("10 hours a week"), "{out}");
    }

    #[test]
    fn an_unfetched_link_tells_the_summarizer_not_to_infer() {
        // Ingestion may not have landed (or may have failed). A bare URL with
        // no caveat invites the summarizer to invent the company from the
        // domain name, which then reaches the coach as fact.
        let out = build_text_input(&bundle(vec![AttachedUrl {
            url: "https://acme.com".into(),
            extract: None,
        }]));
        assert!(out.contains("https://acme.com"), "{out}");
        assert!(out.contains("do not infer"), "{out}");
        assert!(!out.contains("## Attached page:"), "{out}");
    }

    #[test]
    fn notes_still_lead_and_empty_input_stays_empty() {
        let mut b = bundle(vec![]);
        b.prospect_notes = "VP Ops at Acme".into();
        b.call_notes = "second call".into();
        let out = build_text_input(&b);
        assert!(out.starts_with("## About the prospect"), "{out}");
        assert!(out.contains("## Context for this call"), "{out}");

        assert_eq!(build_text_input(&bundle(vec![])), "");
    }
}
