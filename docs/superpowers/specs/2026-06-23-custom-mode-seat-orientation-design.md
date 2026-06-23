# Custom-mode seat orientation — design

**Date:** 2026-06-23
**Status:** Draft for review
**Owner:** Jean
**Related:** `docs/CUSTOM_MODES.md`, `services/backend/src/lib/custom_mode_compiler_prompt.ts`, `apps/desktop/src-tauri/src/coach/prompts/custom.rs`

## Problem

Nugget's coach is architected around a single seat: **the user is the performer being coached.** `SpeakerId::Founder` is hardwired to the mic channel (the user) and rendered as the literal label `FOUNDER`; `SpeakerId::Prospect` is the system-audio channel (the counterpart). Discovery, Sales, and Fundraising all fit this — the user is the one talking and being critiqued.

A whole **class** of calls inverts it: the user is the *evaluator / listener* and the other party is the *subject*. Examples the custom-mode compiler itself advertises (`custom_mode_compiler_prompt.ts:5`): a VC taking founder pitches, a recruiter screening a candidate, a PM running a user interview, a journalist vetting a source, a hiring manager doing reference checks. In these, the moves worth flagging belong mostly to the **counterpart**, and the questions worth surfacing are questions the user should ask **the counterpart**.

Today nothing supports that inversion:

1. **Compiler conflates "the methodology's protagonist" with "the user."** Its instruction (line 23) says *"FOUNDER … is the user running the call,"* yet its own worked example — *"I'm a seed VC taking pitches"* — emits every rule as `"FOUNDER cites a TAM figure…"`. At runtime `FOUNDER → mic → the user (the VC)`, so the rules watch the wrong channel.
2. **The runtime shared prompt forbids counterpart critique.** `shared.rs` (used by every custom mode): OUTPUT_FORMAT line 28 — *"FOUNDER lines are the interviewer; PROSPECT lines are the interviewee. Do not flag a FOUNDER line for something the PROSPECT said, or vice versa."*; TONE_RULES line 40 — *"Critique the founder's move, not the prospect's character."*; NOT_A_VIOLATION frames the prospect's words as evidence never to be flagged.
3. **The `FOUNDER` label leaks into user-facing output across surfaces.** `Ask` is fully discovery-hardcoded (`ask.rs:18` *"You are a discovery-call analyst … customer discovery interview"* + `FOUNDER`/`PROSPECT` labels at line 63), so in a VC mode it calls the user "the founder" and refers to the actual founder as "the prospect."

### Evidence (real session)

Session `[redacted]`, mode `custom:[redacted]…` ("Seed VC Pitch Coach"):

- Talk time: **founder (user mic) 27s / 23 utterances**; **prospect (counterpart) 824s / 388 utterances.**
- Coach loop ran 62 ticks, every one `coach: no violation detected`; guidance 62 ticks, every one `no new cards`. No errors.
- The 2 nudges that eventually fired (`VC-02`, `VC-07`) landed on the user's 27s of speech — correct given the rules key on `FOUNDER`, but useless because the pitch (the thing to critique) was entirely on the counterpart channel.

The pipeline is healthy. The mismatch is purely **seat orientation**.

## Existing infrastructure we can build on

The lexical path already models the seat correctly (`lexical.rs:152`):

```
LexicalSpeaker::User       => SpeakerId::Founder   (mic)
LexicalSpeaker::Counterpart => SpeakerId::Prospect  (system)
LexicalSpeaker::Any        => both
```

`CustomMode` already supports a configurable counterpart label via `set_prospect_label` (fundraising uses `INVESTOR`). The design extends these two existing ideas — *user/counterpart targeting* and *per-mode labels* — from the lexical/prospect-only path to the main LLM-coach path and to all transcript-rendering surfaces.

## Goals

- The custom-mode **compiler reliably produces the right orientation from the description** — critique the user, critique the counterpart, or a mix — and keys each rule to the correct speaker.
- Counterpart-targeted rules **actually fire** at runtime.
- User-facing speaker labels (nudges, Ask, audit, export) read correctly for the mode's seat — no more "the founder asked" when the user is the VC.
- **Zero behavior change for existing modes** (built-in and stored custom) unless they are regenerated.

## Non-goals

- No global rename of the `FOUNDER` token. (See Risks.)
- No change to built-in Discovery / Sales / Fundraising prompts or their Mom Test framing.
- No change to the transcript UI's own speaker rendering beyond what label-threading requires (full per-mode transcript-UI relabeling is a deferred follow-up — was "Approach 3").

## Design overview

Two additive concepts on `CustomMode`, both defaulted so old data is untouched:

1. **Per-rule `target`** (`user` | `counterpart` | `any`, default `user`) — which channel the rule fires on. Mirrors `lexical_match.speaker`.
2. **Per-mode seat labels** (`user_label`, `counterpart_label`) — display tokens substituted wherever the transcript is rendered into a prompt or surfaced to the user. Default to `FOUNDER` / `PROSPECT` (fundraising keeps `INVESTOR`).

The compiler infers the user's **seat** from the description and sets both. The runtime renders a **seat-aware** coach prompt and threads the labels through every surface.

Organized as two logically separable phases that **ship together** as one effort/PR (decided 2026-06-23) — so the coach fires on the right party and reads correctly at the same time.

---

## Phase 1 — Functional fix (rule targeting + seat-aware coach)

Makes nudges fire on the correct party.

### 1a. Data model (`coach/custom_mode.rs`)

- Add `target: RuleTarget` to `MethodologyRule`, where `RuleTarget` = `User | Counterpart | Any`.
- `#[serde(default)]` → `User`, so stored v1 modes deserialize unchanged.
- Map to channels exactly as the lexical path does (`User → Founder`, `Counterpart → Prospect`, `Any → both`).

### 1b. Compiler (`services/backend/src/lib/custom_mode_compiler_prompt.ts`)

- **Fix the contradiction.** Replace "FOUNDER is the user running the call" with an explicit seat model: the user is whoever is on the mic; rules reference `USER` and `COUNTERPART`, not `FOUNDER`/`PROSPECT`.
- **Detect the seat** from the description and emit a per-rule `target`:
  - *Performer seat* (founder pitching, salesperson, discovery interviewer): the user does the consequential talking → critique rules `target: user`.
  - *Evaluator seat* (VC, recruiter, PM interviewer, journalist, reference-checker): the counterpart is the subject → claim/hype/handwave rules `target: counterpart`; rules about the user's *own* listening lapses (getting wooed, not probing, over-talking) `target: user`.
- **Two worked examples** in the prompt — one performer-seat, one evaluator-seat — so the model has a template for both. Rewrite the existing seed-VC example so its claim rules are `target: counterpart`.
- **Orient `guidance_focus`** to the party being probed (for evaluator modes, the question families to dig into on the counterpart).
- This is server-side and iterates without a desktop release. It can emit `target` before any desktop understands it — old clients ignore the field and default to `user` (current behavior, no regression); new clients honor it.

### 1c. Runtime coach prompt (`coach/prompts/custom.rs`)

- Group rules by `target`. Render them under headers that name the speaker each rule watches, using the mode's labels.
- Select a **seat-aware** OUTPUT_FORMAT / NOT_A_VIOLATION / TONE:
  - When the mode has any `counterpart`/`any` rules, use new shared variants that *permit* flagging the counterpart's claims and drop the "critique the founder's move, not the prospect's character" instruction for those rules.
  - User-targeted rules keep the existing behavior.
- New constants live alongside the current ones in `shared.rs` (e.g. `OUTPUT_FORMAT_SEATED`, `NOT_A_VIOLATION_SEATED`) — the existing constants and all built-in prompts are untouched.
- Verify a counterpart-targeted nudge round-trips through `parse_nudge_text` and `anchor_for_quote` (both already speaker-agnostic).

### 1d. Back-compat

- A mode with no `target` (all default `user`) and default labels must render a prompt **semantically identical** to today. Locked by a snapshot test.

---

## Phase 2 — Label leak (per-mode seat labels across surfaces)

Fixes "the founder asked…" everywhere.

### 2a. Data model

- Add `user_label` / `counterpart_label` to `CustomMode` (`#[serde(default)]` → `FOUNDER` / `PROSPECT`).
- Compiler emits both (see Decisions for the convention).

### 2b. Thread labels through every transcript renderer

Today `SpeakerId::Founder` is hardcoded to `"FOUNDER"`; only the prospect side is configurable. Generalize:

- `coach/loop.rs` — add a `founder_label` alongside the existing `prospect_label` (used in `build_user_prompt`, `build_coach_prompt`, `snapshot_for_state`).
- `coach/ask.rs` — make Ask **mode-aware**: parameterize both the speaker labels and the discovery-specific system-prompt framing ("discovery-call analyst" / "customer discovery interview") off the session's mode.
- `audit/mod.rs` — extend `build_user_prompt_with_label` to take both labels (currently only the prospect side).
- Transcript export / share / replay renderers (`commands.rs:3956`, `:4315`, `:5823`) — use the mode's labels.

Labels are resolved from the session's `mode`: built-ins use their fixed mapping; custom modes read `user_label`/`counterpart_label` from the stored `CustomMode`.

### 2c. Telemetry

Per CLAUDE.md ("instrument every new user-facing feature," counts/enums only): add a counts-only signal for how many compiled modes use counterpart/any targeting, so we can see whether evaluator-seat modes get adopted. No content.

---

## Decisions

- **Label convention (resolves open question #2):** asymmetric seats.
  - **User's own seat → always `YOU`** (custom modes). The surfaces that name the user's seat all address the user directly — Ask ("*you* asked … the *founder* claimed …"), audit ("*you* accepted the TAM claim"), and nudges (already second-person imperatives) — so `YOU` reads better than any role label, and the compiler never has to pick (removing a bad/colliding-label failure mode).
  - **Counterpart → compiler-picked domain label** — uppercase, ≤ ~12 chars, distinct from `YOU` (`FOUNDER`, `CANDIDATE`, `SOURCE`, `INVESTOR`…), falling back to `THEM` when no clean role exists. This is the only token that carries domain meaning, so it's the only one the compiler must get right.
  - **Defaults (back-compat):** built-in modes and stored v1 custom modes keep `FOUNDER` / `PROSPECT` (fundraising `INVESTOR`). The `YOU` + domain-counterpart convention applies to **newly compiled** custom modes.
  - Minor deferred tradeoff: a transcript shared with a teammate reads slightly oddly as `YOU:`; sharing is local-only/pre-PMF, so not addressed here.
- **Phasing:** both phases **ship together** in one effort/PR. They remain logically separable (Phase 1 = functional rule-targeting fix; Phase 2 = label leak) but release as a unit.

## Testing strategy

No eval harness exists today (per CLAUDE.md). Four tiers, cheapest first:

1. **Deterministic Rust unit tests (bulk).** Extend `custom.rs`'s prompt-assembly suite: counterpart-targeted rules select the seated OUTPUT_FORMAT; labels substitute correctly; **back-compat snapshot** proving a target-less v1 mode + default labels renders identically to today. Same for `ask.rs` / `audit/mod.rs` label rendering.
2. **Compiler structure eval (the "generation is good at it" gate).** Fixture set of ~6–8 descriptions (founder pitching, VC taking pitches, recruiter screening, PM user interview, journalist vetting a source, sales discovery) → run through the real compiler → assert each produces correct per-rule `target`, seat labels, and guidance orientation. Opt-in script (not CI; it's an LLM call).
3. **Real-transcript replay (strongest — fixture already exists).** Recompile "Seed VC" with counterpart targeting and re-run it over session `[redacted]` (824s of the actual founder talking) via the experimental **ReplayPanel** → confirm counterpart rules now fire where the founder made claims. Replay a discovery session → confirm zero regression.
4. **Manual dogfood.** One live pitch practice → eyeball nudges + Ask output for correct seat labeling.

## Risks & mitigations

| Risk | Mitigation |
|---|---|
| Global `FOUNDER` rename breaks hand-tuned built-in prompts (`discovery.rs`, `shared.rs`, `fundraising.rs`, `state.rs`) and Mom Test framing | **Not doing it.** Per-mode labels with current defaults; built-ins render byte-identical. New seated prompt constants are additive. |
| Existing stored custom modes silently change behavior | All new fields default to current behavior; old modes are byte-identical until regenerated. |
| Existing custom modes don't auto-improve (stored rules have no `target`) | Documented; user regenerates the mode (cheap). Consider a "regenerate" affordance as a follow-up. |
| Compiler emits `target` before desktop honors it | Safe — old clients default to `user` (= today's behavior); benefit appears once the runtime release lands. |
| Counterpart-critique tone slips into "critique their character" | Seated TONE variant keeps the skeptical-but-fair framing; covered by prompt review + dogfood. |

## Open questions / follow-ups

- Full per-mode transcript-**UI** relabeling (the deferred "Approach 3") — show seat labels in the rendered transcript view, not just in prompts/output.
- Migration UX for regenerating existing custom modes to pick up targeting.
- Whether built-in modes should also adopt the `user_label`/`counterpart_label` fields for uniformity (cosmetic; no behavior change).
