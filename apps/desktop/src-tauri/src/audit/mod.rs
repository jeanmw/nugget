use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scorecard {
    pub specificity_score: f32,
    pub past_evidence_score: f32,
    pub founder_talk_ratio: f32,
    pub leading_question_rate: f32,
    pub hypothetical_acceptance_rate: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditHighlight {
    pub kind: String,
    pub headline: String,
    pub quote: String,
    pub commentary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissedFollowup {
    pub prompt: String,
    pub rationale: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MethodologyAudit {
    pub id: String,
    pub session_id: String,
    pub created_at: String,
    pub headline: String,
    pub summary: String,
    pub scorecard: Scorecard,
    pub highlights: Vec<AuditHighlight>,
    pub missed_followups: Vec<MissedFollowup>,
    pub recommended_next_questions: Vec<String>,
}

pub async fn generate_audit(_session_id: &str) -> Result<MethodologyAudit> {
    // TODO: fetch transcript, run post-call audit prompt (Sonnet default), validate
    // against the JSON schema in packages/prompts/audit/schema.json, persist to store.
    unimplemented!("methodology audit generation not yet implemented")
}
