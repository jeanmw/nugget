# Sales Mode v1 — Implementation Plan

## Context

Nugget currently has one coaching mode (Discovery / Mom Test). We're adding **Sales — First Call**: a second mode for founders running their first commercial conversation with a prospect. The methodology spine is Mom Test (cross-mode) + SPIN Selling (in-call structure) + MEDDIC (post-call audit). 12 new detectors, 5 of which are stateful (need call-level flags that the 90s rolling window can't provide). The biggest architectural question is how to maintain that call-level state.

---

## 1. Architecture Decision: Call-Level State

**Recommendation: Option 2 — Periodic state extraction (separate loop, 90s tick, Haiku)**

Why this is the cleanest fit:

- **Matches existing patterns.** The codebase already runs two independent async loops (coach 12s, guidance 15s) against the same `Arc<Mutex<TranscriptBuffer>>`. A third loop at 90s fits naturally.
- **Semantic flags need LLM classification.** "Has budget been surfaced?" is not tractable as regex. A focused Haiku call asking "which of these flags should flip?" is the right tool.
- **Keeps the coach loop fast and cache-stable.** The state flags (~50 tokens) go into the user message, not the system prompt. The sales system prompt stays cache-stable across ticks — critical for COGS.
- **Clean separation of concerns.** State extraction (full-call → flags) is decoupled from violation detection (rolling window + flags → nudge). Each can be iterated independently.
- **Audit gets final state for free.** When the session ends, `commitmentSecured` and `nextStepCaptured` come from the final `CallState` rather than re-deriving from transcript.

**Cost model:** One Haiku call every 90s. Each tick sends: current flags (~100 tokens) + new utterances since last tick (~500 tokens) + focused system prompt (~300 tokens). On a 30-minute call, that's ~20 extraction ticks at ~900 input tokens each = ~18K total input tokens. Negligible vs. the 12s coach ticks.

### STATE_EXTRACTION_PROMPT (full text)

```
You are a call-state tracker for a founder's first sales conversation with a prospect. You maintain a set of boolean flags that summarize what has happened across the ENTIRE call so far. You receive the flags' current values and a batch of new transcript utterances. Your job: decide which flags (if any) should flip from false to true based on the new content.

## Flag definitions

Each flag is monotonic — once true, it stays true for the rest of the call.

1. budget_surfaced
   FLIP TO TRUE when: either party explicitly mentions budget, spend, pricing, cost allocation, procurement process, how they fund tools in this area, or a specific dollar amount related to the problem or solution category. Includes: "we have budget for this", "we spend $X on...", "our team doesn't have budget for new tools right now", "who owns the budget for..."
   STAY FALSE when: general cost complaints ("it's expensive"), ROI discussion about the problem itself ("costs us time"), or mentions of competitor pricing in passing without connecting to their own budget.

2. commitment_captured
   FLIP TO TRUE when: either party commits to a SPECIFIC next action that has at least one of: a date/timeframe, named participants, or a concrete deliverable. Examples: "let's schedule 30 minutes next Tuesday", "I'll get you in front of our VP of Sales", "send me a pilot proposal and I'll review it by Friday", "let's do a paid proof-of-concept starting next month."
   STAY FALSE when: vague follow-ups ("let's stay in touch", "send me some info", "I'll think about it", "let's circle back"), compliments disguised as interest ("love it, keep me posted"), or conditional statements ("if X then maybe we could Y").

3. problem_question_asked
   FLIP TO TRUE when: the founder asks at least one question that directly probes a specific problem, pain, challenge, or friction the prospect faces. The question must be about the prospect's situation, not a rhetorical or leading question. Examples: "what's the biggest challenge your team faces with X?", "walk me through what happens when Y breaks", "how are you handling Z today?"
   STAY FALSE when: the founder only asks Situation-level questions (team size, role, company stage, tools they use) without connecting them to a problem, or asks leading questions that assume the answer ("don't you find that X is painful?").

4. problem_explored
   FLIP TO TRUE when: the prospect has described at least one concrete problem with specifics — dates, frequency, affected people, cost, workflow disruption, or specific examples. The prospect must have gone beyond naming the problem to describing its texture. Examples: "our reps spend 30-40% of their time on manual data entry after calls", "last quarter we lost three deals because the handoff between SDR and AE was too slow."
   STAY FALSE when: the prospect acknowledges a problem only in the abstract ("yeah, that's definitely a challenge for us"), gives a one-word confirmation, or describes a problem that is purely hypothetical/future.

5. pain_confirmed
   FLIP TO TRUE when: the prospect explicitly signals that the problem HURTS — it costs them something real (time, money, deals, morale, customers), frustrates them personally, or is actively causing negative outcomes they care about fixing. The signal must come from the prospect, not the founder projecting pain. Examples: "it's the worst part of my week", "we're bleeding revenue because of this", "I've been trying to fix this for six months."
   STAY FALSE when: the prospect describes the problem neutrally without emotional or economic weight ("yeah, it's not ideal"), or when only the founder has asserted that the problem is painful.

6. value_articulated
   FLIP TO TRUE when: the prospect has articulated what solving the problem would mean to them in concrete terms — time saved, revenue gained, risk reduced, deals closed faster, headcount freed up, or other measurable impact. Must be the prospect's own framing, not the founder's. Examples: "if I could get that hour back I'd be running another deal", "that would probably save us $50K a quarter", "we'd be able to onboard new reps in half the time."
   STAY FALSE when: the prospect expresses generic interest ("that would be nice", "sounds helpful") without quantifying or specifying the impact, or when only the founder has articulated the value proposition.

## Rules

- Only flip flags from false to true. Never flip true back to false.
- Base your judgment ONLY on what was explicitly said in the transcript. Never infer flags from the prospect's role, company size, industry, or other assumptions. If it wasn't said, the flag stays false.
- When in doubt, leave the flag as false. A missed flip is corrected on the next tick; a false positive is permanent and distorts coaching.
- Evaluate the new utterances in context of the conversation flow, but only flip based on evidence in the new batch.

## Output

Return ONLY a JSON object with the flags that should change. Omit flags that stay the same. If no flags change, return an empty object {}.

Example: if budget_surfaced and pain_confirmed should flip to true, return:
{"budget_surfaced": true, "pain_confirmed": true}

Return raw JSON, no markdown fences.
```

### Integration

New file `coach/state.rs`:
- `CallState` struct — 6 monotonic boolean flags + `last_updated_t`
- `run_state_loop()` — 90s tick, reads new utterances since last extraction, calls Haiku, merges returned flags into state via OR (monotonic), updates `Arc<RwLock<CallState>>`, persists to `sessions.session_state_json`
- The state loop only spawns for Sales Mode sessions — Discovery is entirely unaffected

Both the coach loop and the guidance loop read `CallState` from the shared `Arc<RwLock<CallState>>` each tick and inject a `## Call state` block into the user prompt:
```
## Call state (updated every 90s — treat as ground truth)
- budget_surfaced: false
- commitment_captured: false
- problem_explored: true
- pain_confirmed: true
- value_articulated: false
- elapsed_min: 22
- planned_min: 30
```

The sales system prompt references these flags explicitly in detector descriptions (e.g., "If `budget_surfaced` is false AND `elapsed_min` > 20, fire S-05"). Elapsed time is computed from `SessionContext.session_start` (already available in the buffer), not from state extraction.

---

## 2. Module Structure

### New Rust files

| File | Purpose |
|------|---------|
| `coach/prompts/mod.rs` | Module root |
| `coach/prompts/discovery.rs` | Discovery `COACH_SYSTEM_PROMPT` + `GUIDANCE_SYSTEM_PROMPT` (extracted verbatim from `loop.rs` and `guidance.rs`) |
| `coach/prompts/sales.rs` | Sales `COACH_SYSTEM_PROMPT` + `GUIDANCE_SYSTEM_PROMPT` (12 detectors, SPIN framework, no methodology names) |
| `coach/prompts/shared.rs` | Shared preamble: output JSON format, tone rules, null-is-valid, one-nudge-max, don't-interrupt. Used by both modes' prompts. |
| `coach/state.rs` | `CallState` struct, `STATE_EXTRACTION_PROMPT`, `run_state_loop()` |
| `audit/sales.rs` | Sales audit `SYSTEM_PROMPT`, `SalesAudit` / `SalesScorecard` / `MeddicCoverage` / `SpinFlow` / `CommitmentSecured` / `NextStepCaptured` Rust types |

### New frontend files

| File | Purpose |
|------|---------|
| `components/SalesReport.tsx` | Top-level Sales audit view (replaces `CoachingReport` when mode is sales) |
| `components/MeddicGrid.tsx` | 6-element MEDDIC coverage grid with status/evidence/gap |
| `components/SpinFlowCard.tsx` | SPIN question counts + skipped-implication callout |
| `components/CommitmentCard.tsx` | Time/reputation/money currencies display |
| `components/SegmentedControl.tsx` | Reusable mode selector (used on Plan page) |

### Mode enum

Defined in `coach/mod.rs`:
```rust
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode { #[default] Discovery, Sales }
```

### How mode is plumbed

1. **DB:** `sessions.mode TEXT NOT NULL DEFAULT 'discovery'`
2. **Store DTOs:** `SessionSummary`, `SessionDetail`, `PlannedSessionSummary` gain `mode: String`
3. **Commands:** `create_planned_session`, `start_live_session`, `start_recording_from_plan` accept optional `mode` param (defaults to `"discovery"`)
4. **Orchestration:** `run_live_recording` reads mode, selects prompts, conditionally spawns state loop
5. **IPC/types.ts:** Session types gain `mode: "discovery" | "sales"`

The `compose_system_prompt(base, founder_context, live_context_summary)` function is already mode-agnostic — it accepts any base prompt. No changes needed.

The `run_coach_loop()` function already takes `system_prompt: String` as a parameter. The orchestrator just passes a different string for sales mode. No signature changes to the coach loop itself.

---

## 3. Shared Detectors (5 cross-mode)

The 5 shared triggers (compliment/warm noise, wishy-washy outcome, pitching-when-probing, leading-by-framing, generic activity claims) exist in both modes with different recommended actions.

**Approach:** At the prompt level, not the Rust level. The shared trigger descriptions live in `coach/prompts/shared.rs` as const string fragments that both `discovery.rs` and `sales.rs` embed into their system prompts via string concatenation or `include_str!`. Each mode's prompt wraps the shared trigger with its own recommended-action text.

This means:
- Discovery's system prompt text for these 5 triggers is byte-identical to today (just sourced from a different file).
- Sales' system prompt has the same trigger descriptions but different action text.
- No shared Rust-level detection logic — the LLM does all detection in both modes.

The regression check verifies Discovery's composed system prompt is byte-identical before and after the extraction.

---

## 4. Tightened Detector Action Text (≤15 words)

All Sales Mode nudge actions are capped at 15 words, matching Discovery's 6-12 word pill norm. The spec's longer action text is intent guidance for prompt engineering; the actual pill text is the tightened version below.

| ID | Severity | Action text (pill) |
|----|----------|-------------------|
| S-01 | warn | Skip setup — ask when the problem last caused them pain. |
| S-02 | critical | Stop — ask what that costs them before you pitch. |
| S-03 | warn | Pitch in question form. Ask: "if solved, what changes for you?" |
| S-04 | critical | Compliment, not commitment. Ask for a concrete next step now. |
| S-05 | warn | No budget surfaced. Ask how they fund work in this area. |
| S-06 | critical | "Maybe" costs more than "no." Ask what makes this a yes or no. |
| S-07 | warn | Probe the diagnosis before you accept their framing. |
| S-08 | warn | Feature checklist. Re-anchor on what makes this a clear yes. |
| S-09 | critical | Lock in the next step now. Time, reputation, or money. |
| S-10 | observe | Transition now — ask what's going wrong in their world today. |
| S-11 | warn | Free deliverable — ask for something back first. |
| S-12a | warn | Too early to close. Ask them to walk you through the last time it hit. |
| S-12b | warn | Pain confirmed — escalate. Propose a pilot or intro. |

The sales system prompt includes these as the exact `text` field the model should emit. The model may paraphrase slightly to fit context, but must stay under 15 words.

---

## 5. Context Summarization Update

For Sales Mode, `coach/context.rs` uses a mode-aware system prompt that adds a 5th section:

```
KNOWN COMMERCIAL CONTEXT: Budget, procurement, decision process, timeline, or competitive
landscape signals that are EXPLICITLY STATED in the source materials. Extract only what is
directly written — never infer commercial context from the prospect's role, company size,
industry, or title. If no commercial context is explicitly stated in the materials, write
"None stated in pre-call materials." Do not guess.
```

**Critical conservative bias:** Hallucinated commercial context is worse than no context. The extraction prompt demands explicit source evidence. "CFO at a 500-person company" does NOT imply budget authority or a buying signal — the extraction should report nothing unless the source materials say something concrete about budget, process, or competition.

The coach prompt references this to calibrate detectors:
- S-05 (budget) is suppressed if budget was explicitly surfaced in pre-call materials
- S-08 (feature comparison) is calibrated if competitors were named pre-call

`maybe_summarize_and_save()` receives `mode` and selects the appropriate system prompt.

---

## 6. DB Migration

Using the existing `add_column_if_missing` pattern in `Store::init_schema`:

```rust
add_column_if_missing(&conn, "sessions", "mode", "TEXT NOT NULL DEFAULT 'discovery'")?;
add_column_if_missing(&conn, "sessions", "session_state_json", "TEXT")?;
```

- `mode` defaults to `'discovery'` — all existing sessions are automatically Discovery
- `session_state_json` stores serialized `CallState` as JSON. NULL for Discovery sessions and for Sales sessions before first extraction tick

No new tables. The audit JSON is already an opaque blob in `audits.audit_json` — different shapes for Discovery vs. Sales need no schema change.

---

## 7. Audit Type Design

### Rust side

The audit JSON is stored as an opaque blob. For the IPC boundary, return `serde_json::Value` with a `mode` discriminant field injected, and let TypeScript narrow:

```rust
// In get_audit command
let mode = session.mode;
let mut val: serde_json::Value = serde_json::from_str(&raw)?;
val["mode"] = serde_json::Value::String(mode);
Ok(val)
```

For audit generation, `audit/mod.rs` dispatches by mode:
```rust
match mode {
    "sales" => audit::sales::generate_sales_audit(/* ... */),
    _ => audit::generate_audit(/* existing, unchanged */),
}
```

### TypeScript side

Discriminated union:
```typescript
interface BaseAudit { id: string; sessionId: string; createdAt: string; callSummary?: CallSummary }

interface DiscoveryAudit extends BaseAudit {
  mode: "discovery";
  headline: string; summary: string; scorecard: Scorecard;
  highlights: AuditHighlight[]; /* ... existing fields */
}

interface SalesAudit extends BaseAudit {
  mode: "sales";
  callQualityScorecard: SalesQualityScorecard;
  meddicCoverage: MeddicCoverage;
  spinFlow: SpinFlow;
  commitmentSecured: CommitmentSecured;
  nextStepCaptured: NextStepCaptured;
  highlights: AuditHighlight[];
  recommendedNextQuestions: string[];
  followupEmailContext: FollowupEmailContext;
}

type Audit = DiscoveryAudit | SalesAudit;
```

MEDDIC status handling: `not_yet_appropriate` renders as neutral (no color, no flag). `absent` is a real miss (red). `covered` is green. `partial` is amber. The `MeddicGrid` component handles this.

---

## 8. Email Templates

5 new Sales-specific template types (per spec), dispatched when `session.mode === "sales"`:

| Kind | Default when | Purpose |
|------|-------------|---------|
| `next_step_confirm` | `nextStepCaptured.captured === true` | Confirm the specific commitment |
| `surface_missed_element` | `followupEmailContext.suggestedFollowupType === "surface_a_missed_element"` | Re-ask what wasn't covered; references `primaryMissedElement` |
| `recap_reframe` | S-07 or S-08 fired during call | Non-pushy reframe |
| `champion_enablement` | Audit MEDDIC `champion.status === "covered"` | Internal-selling ammo for the champion |
| `cool_clean_exit` | Call isn't a fit | Write the "no" for them |

Note: `champion_enablement` defaults from the audit's MEDDIC champion element status, not from a CallState flag. Champion emergence is a richer assessment than a boolean flag — it requires evaluating whether the prospect is genuinely internal-selling vs. just being polite. The audit's MEDDIC analysis is the right place for that judgment.

The `draft_followup_email` command receives `mode` from the session and dispatches to the appropriate intent block. The email system prompt's core rules (no methodology refs, ≤6 sentences, banned phrases) are shared.

The `FollowupEmailSection.tsx` renders `SALES_KINDS` when mode is sales, `DISCOVERY_KINDS` when mode is discovery. Same component, different options array.

---

## 9. Auto-Suggest Branching

`suggest_call_plan` receives a `mode` parameter:
- **Discovery:** Existing Mom-Test-aligned questions (unchanged)
- **Sales:** SPIN-shaped agenda — 2-3 Problem questions, 2-3 Implication questions, 1-2 Need-Payoff questions, plus Economic Buyer / Decision Process checks if not in prospect context

Same return shape (ordered list of question strings). Same IPC interface. Only the generation prompt changes. Questions should be reorderable in the UI (already supported by the existing agenda question list).

---

## 10. UI Changes

### Plan.tsx
- Segmented control at top: Discovery / Sales. Defaults to last-used mode (localStorage key `nugget.lastMode`).
- Helper text under selector: "Discovery is for customer research. Sales is for commercial conversations with a prospect you've already qualified for interest."
- Mode flows into `createPlannedSession({ ..., mode })`.
- Auto-suggest dispatches by mode.

### Home.tsx
- Primary "Start session" button gets a dropdown split: "Discovery call" / "Sales call".
- "Plan upcoming call" stays as-is (mode is selected on the Plan page).

### LiveSession.tsx
- Small mode chip in session header (subtle, display-only).
- Mode is set before recording starts. No live toggle — the "wrong mode" case is handled by a first-nudge-gated toggle (see below).

**First-nudge-gated mode toggle:** The mode chip in the session header is clickable until the first `coach:nudge` event fires. Clicking it calls `switch_session_mode(session_id, new_mode)` which:
1. Cancels current coach/guidance/state loops via the existing `watch::Receiver<bool>` cancel channel
2. Updates `sessions.mode` in DB
3. Respawns coach/guidance loops (and state loop if switching to Sales) with the new mode's prompts
4. The session's transcript, context summary, plan, and attachments are all preserved — only the coaching mode changes

After the first nudge fires, the chip becomes display-only with a tooltip: "Mode is locked after coaching starts." This handles the "I started the wrong mode" case without requiring the founder to stop, re-enter their plan data, and restart while the prospect waits.

If the user switches mode pre-first-nudge, the cost is one prompt-cache miss on the new system prompt — negligible since only 0-3 coach ticks have fired at that point.

### ReviewSession.tsx
- Tab 2 (Coaching report) renders `CoachingReport` for Discovery, `SalesReport` for Sales.
- Tab 4 (Follow-up email) uses mode-appropriate template kinds.
- All other tabs (Summary, Transcript) work for both modes. Summary gains some mode-aware content (SPIN flow summary for Sales, existing callSummary for Discovery).

### Audit.tsx (standalone)
- Dispatches to `CoachingReport` or `SalesReport` based on audit mode. Same pattern as ReviewSession.

---

## 11. Sequenced Passes

### Pass A: Infrastructure + State Architecture
**Scope:** Mode plumbing without behavioral change. Discovery equivalence gate.

1. Extract Discovery prompts from `loop.rs` and `guidance.rs` into `coach/prompts/discovery.rs` (byte-identical re-exports).
2. Add `SessionMode` enum + `mode` column + `session_state_json` column.
3. Update Store DTOs, commands, and IPC to carry `mode`.
4. Mode-aware prompt selection in `run_live_recording` (Discovery selects same prompts as before).
5. Add prompt snapshot regression test — `cargo test` compares Discovery's composed system prompt against golden file.
6. Implement `switch_session_mode` command (cancel loops, update DB, respawn with new prompts).

**Verification checkpoint:**
- `cargo test` passes, including prompt snapshot test
- Build and run the app — all existing sessions show as Discovery, behavior unchanged
- Create a new session — defaults to Discovery

### Pass B: Sales Prompts + State Extraction + Detectors
**Scope:** The actual coaching intelligence. Reviewed before any UI work.

1. Write sales coach system prompt (12 detectors with ≤15-word actions, shared trigger fragments, SPIN framework, no methodology names).
2. Write sales guidance system prompt.
3. Implement `coach/state.rs` — `CallState`, extraction prompt (as specified in §1 above), `run_state_loop()`.
4. Wire state loop into `run_live_recording` (Sales mode only).
5. Wire `CallState` injection into coach and guidance user prompts for Sales mode.
6. Write the 7 provided worked examples as regression fixtures.
7. Generate 2-3 additional examples per remaining detector.
8. Run the full regression suite and iterate prompts until all fixtures pass.

**Verification checkpoint:**
- Review of the actual sales system prompt text before proceeding
- Regression suite: all 7+ provided examples produce expected nudge (or null)
- Discovery regression still passes (no cross-contamination)
- Manual dogfood: replay a sales-style audio file, verify nudges fire correctly

### Pass C: Sales Audit + Email + Auto-Suggest
**Scope:** Post-call surfaces.

1. Write sales audit system prompt and types in `audit/sales.rs`.
2. Mode-aware dispatch in `spawn_audit_generation`.
3. Sales email template intents in `commands.rs`.
4. SPIN-shaped auto-suggest prompt.
5. Mode-aware context summarization (KNOWN COMMERCIAL CONTEXT section with conservative-bias prompt).

**Verification checkpoint:**
- Feed known sales transcript → verify audit JSON shape matches spec
- Generate emails in Sales mode → verify templates work
- Auto-suggest in Sales mode → verify SPIN-shaped output
- Discovery audit/email/suggest unchanged

### Pass D: Frontend
**Scope:** UI changes.

1. Mode selector on Plan page (segmented control) + Home dropdown.
2. Mode chip + first-nudge-gated toggle on LiveSession.
3. `SalesReport.tsx` + `MeddicGrid.tsx` + `SpinFlowCard.tsx` + `CommitmentCard.tsx`.
4. Mode-aware audit rendering in ReviewSession.
5. Mode-aware email template picker in FollowupEmailSection.
6. TypeScript type updates for discriminated Audit union.

**Verification checkpoint:**
- Visual QA: Discovery mode looks identical to today
- Visual QA: Sales mode renders correctly — MEDDIC grid, SPIN flow, commitment card, email templates
- Mode selector works on Plan page, persists to session
- Mode toggle works pre-first-nudge, locks after first nudge

---

## 12. Design Decisions (Resolved)

1. **State extraction model:** Haiku. Cheap, flags are monotonic so false negatives self-correct on the next tick. Can upgrade to Sonnet later if accuracy proves insufficient in dogfooding.
2. **Guidance loop gets CallState:** Yes. Both coach and guidance loops receive the shared `Arc<RwLock<CallState>>`. Guidance uses it to avoid suggesting questions about topics already covered (e.g., won't suggest "ask about budget" when `budget_surfaced` is true). ~50 extra tokens per guidance tick.
3. **Mode switch:** First-nudge-gated toggle in LiveSession header. Clickable until first nudge fires, then display-only. Implemented via loop cancel + DB update + loop respawn. Session data (transcript, plan, context) preserved across the switch.
4. **Composite score for Sales:** MEDDIC coverage percentage. Formula: `(covered_count * 1.0 + partial_count * 0.5) / total_elements * 100`. Elements with `not_yet_appropriate` status are excluded from the denominator (they don't count against the founder). **Stability note:** This score formula is a dogfood-week question. It should NOT be surfaced prominently in the Sessions list UI until we have enough sessions to know the distribution is stable and informative. During dogfooding, show it in the audit detail but not as a primary sort/ranking signal.
5. **`callSummary` is shared.** Both modes produce the same `callSummary` shape (`headline`, `keyTakeaways`, `nextSteps`). It's content-focused (what was learned about the prospect), not methodology-focused, so it works cleanly for both modes. The Summary tab renders identically; methodology-specific content (SPIN flow, MEDDIC grid, scorecard) lives on the Coaching Report tab.
6. **Champion email default:** From audit MEDDIC `champion.status`, not from CallState. Champion emergence requires richer judgment than a boolean flag — it's an audit-level assessment.

---

## Critical Files for Implementation

| File | What changes |
|------|-------------|
| `src-tauri/src/coach/loop.rs` | Extract SYSTEM_PROMPT to prompts module, add CallState injection for sales user prompt |
| `src-tauri/src/coach/guidance.rs` | Extract SYSTEM_PROMPT to prompts module, add CallState injection for sales |
| `src-tauri/src/coach/mod.rs` | Add SessionMode enum, add `pub mod prompts; pub mod state;` |
| `src-tauri/src/coach/context.rs` | Mode-aware summary prompt (KNOWN COMMERCIAL CONTEXT with conservative bias) |
| `src-tauri/src/commands.rs` | Mode plumbing in session lifecycle, mode-aware prompt selection in run_live_recording, switch_session_mode command, state loop spawning, email/suggest dispatch |
| `src-tauri/src/store/mod.rs` | DB migration (mode + session_state_json columns), mode in DTOs and queries |
| `src-tauri/src/audit/mod.rs` | Mode-aware audit dispatch |
| `src/lib/types.ts` | Discriminated Audit union, mode on session types, Sales audit interfaces |
| `src/lib/ipc.ts` | Mode parameter on session/plan/suggest commands |
| `src/routes/Plan.tsx` | Segmented control, mode in create/update |
| `src/routes/Home.tsx` | Dropdown split button |
| `src/routes/LiveSession.tsx` | Mode chip + first-nudge-gated toggle |
| `src/routes/ReviewSession.tsx` | Mode-aware tab content dispatch |
| `src/components/FollowupEmailSection.tsx` | Mode-aware template kinds |
