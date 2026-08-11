import { Hono } from 'hono';
import { zValidator } from '@hono/zod-validator';
import { z } from 'zod';
import type { DB } from '../db/index.js';
import type { Logger } from '../logger.js';
import { generateId } from '../lib/crypto.js';

export interface TelemetryRouteDeps {
  db: DB;
  log: Logger;
}

const osEnum = z.enum(['macos', 'windows', 'linux']);

// Provider/model strings are kept loose at the backend so adding a new
// provider on the desktop client doesn't require a backend deploy. Bounds
// here only protect against absurd payload sizes.
const shortCode = z.string().min(1).max(64).regex(/^[a-z0-9_-]+$/);

const baseEvent = z.object({
  install_id: z.string().uuid(),
  app_version: z.string().min(1).max(32),
  os: osEnum,
  os_version: z.string().max(64).optional(),
  client_ts: z.number().int().nonnegative(),
});

const eventSchema = z.discriminatedUnion('type', [
  baseEvent.extend({
    type: z.literal('app_launched'),
    attrs: z.object({ first_launch: z.boolean() }),
  }),
  baseEvent.extend({
    type: z.literal('session_started'),
    attrs: z.object({
      source: z.enum(['live', 'file']),
      audio_layout: z.enum(['stereo_mic_system', 'mono']),
      platform_audio_fallback: z.boolean(),
      // Added later — optional so clients predating it still validate. Why
      // capture degraded to one channel: platform_audio_fallback says THAT
      // it did but never why, which is the difference between a user-fixable
      // permission problem and our own helper failing.
      mono_reason: z
        .enum(['screen_recording_denied', 'system_audio_failed', 'mic_failed'])
        .optional(),
      // Added later — optional so clients predating mode tagging still
      // validate. mode_kind buckets the session by coaching mode;
      // custom_mode_id is the opaque per-install/shared mode identifier
      // (never the user-authored mode name or description).
      mode_kind: z.enum(['discovery', 'sales', 'fundraising', 'general', 'custom']).optional(),
      custom_mode_id: z.string().min(1).max(64).optional(),
      // Added later — optional so clients predating Practice Mode still
      // validate. true = spoken AI-roleplay session; lets the retention
      // universe exclude practice without new plumbing.
      is_practice: z.boolean().optional(),
    }),
  }),
  baseEvent.extend({
    // Practice Mode: session start, paired with session_started
    // {is_practice: true}. Enums/bools only — the persona is identified
    // by kind, never by its label or prompt.
    type: z.literal('practice_session_started'),
    attrs: z.object({
      mode_kind: z.enum(['discovery', 'sales', 'fundraising', 'general', 'custom']),
      persona_kind: z.enum(['archetype', 'user_authored']),
      coached: z.boolean(),
      // Added in Pass 2 — optional for Pass-1 clients. The counterbalanced
      // per-install default arm; compared against `coached` for the
      // self-selection analysis.
      default_arm: z.enum(['coached', 'uncoached']).optional(),
      // Added later — optional so clients predating per-session scenarios
      // still validate. Whether the setup screen's "what are you rehearsing
      // for?" was filled in; a bool, never the scenario text.
      has_scenario: z.boolean().optional(),
    }),
  }),
  baseEvent.extend({
    // Practice Mode: session end — the practice engine's behavioral
    // counters + commit→first-audio latency percentiles. Numbers only.
    type: z.literal('practice_session_ended'),
    attrs: z.object({
      duration_sec: z.number().int().nonnegative().max(86_400),
      counterpart_turns: z.number().int().nonnegative().max(10_000),
      passes: z.number().int().nonnegative().max(10_000),
      barge_ins: z.number().int().nonnegative().max(10_000),
      echo_drops: z.number().int().nonnegative().max(100_000),
      tts_chars: z.number().int().nonnegative().max(10_000_000),
      response_latency_p50_ms: z.number().int().nonnegative().max(600_000).optional(),
      response_latency_p95_ms: z.number().int().nonnegative().max(600_000).optional(),
      // Added in Pass 2 — the deterministic behavioral vector (both A/B
      // arms; practice/prosody.rs). All optional for Pass-1 clients and
      // for sessions whose metrics pass failed. Counts/percentages only.
      talk_ratio_founder_pct: z.number().int().min(0).max(100).optional(),
      question_count: z.number().int().nonnegative().max(10_000).optional(),
      open_question_ratio_pct: z.number().int().min(0).max(100).optional(),
      time_to_first_question_sec: z.number().int().nonnegative().max(86_400).optional(),
      monologue_max_sec: z.number().int().nonnegative().max(86_400).optional(),
      // Filler tokens per 100 founder words, ×10 (24 = 2.4).
      filler_per_100_words_x10: z.number().int().nonnegative().max(10_000).optional(),
      founder_response_p50_ms: z.number().int().nonnegative().max(600_000).optional(),
      nudges_fired: z.number().int().nonnegative().max(10_000).optional(),
      // Per-family nudge-compliance aggregates; absent when the family
      // fired nothing (uncoached sessions carry none by construction).
      nudge_openq_fired: z.number().int().nonnegative().max(10_000).optional(),
      nudge_openq_evaluable: z.number().int().nonnegative().max(10_000).optional(),
      nudge_openq_complied: z.number().int().nonnegative().max(10_000).optional(),
      nudge_monologue_fired: z.number().int().nonnegative().max(10_000).optional(),
      nudge_monologue_evaluable: z.number().int().nonnegative().max(10_000).optional(),
      nudge_monologue_complied: z.number().int().nonnegative().max(10_000).optional(),
      nudge_avoid_fired: z.number().int().nonnegative().max(10_000).optional(),
      nudge_avoid_evaluable: z.number().int().nonnegative().max(10_000).optional(),
      nudge_avoid_complied: z.number().int().nonnegative().max(10_000).optional(),
    }),
  }),
  baseEvent.extend({
    // Practice persona lifecycle: a user-authored counterpart was
    // compiled from a description. Success/latency only — never the
    // description, label, or compiled prose.
    type: z.literal('practice_persona_compiled'),
    attrs: z.object({
      success: z.boolean(),
      latency_ms: z.number().int().nonnegative().max(600_000),
    }),
  }),
  baseEvent.extend({
    type: z.literal('practice_persona_saved'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    type: z.literal('session_ended'),
    attrs: z.object({
      duration_sec: z.number().int().nonnegative().max(86_400),
      nudge_count: z.number().int().nonnegative().max(10_000),
      // GUIDANCE-CARD dismissals (key predates nudge dismissal and keeps
      // that meaning); nudge dismissals ride nudge_dismissed_count below.
      dismissed_count: z.number().int().nonnegative().max(10_000),
      // Phase-0 nudge measurement (2026-07) — all optional for clients
      // predating the instrumentation. Interaction counts plus the coach
      // suppression-drop counts by reason (gate cadence / debounce / dwell
      // backstop). Counts only, never content.
      nudge_dismissed_count: z.number().int().nonnegative().max(10_000).optional(),
      nudge_expanded_count: z.number().int().nonnegative().max(10_000).optional(),
      coach_gate_dropped_nudges: z.number().int().nonnegative().max(10_000).optional(),
      coach_gate_dropped_cards: z.number().int().nonnegative().max(10_000).optional(),
      coach_debounce_dropped: z.number().int().nonnegative().max(10_000).optional(),
      coach_dwell_dropped: z.number().int().nonnegative().max(10_000).optional(),
      // Cross-surface content-memory rejections (near-verbatim repeats) —
      // counts only, like every drop reason.
      coach_similar_dropped_nudges: z.number().int().nonnegative().max(10_000).optional(),
      coach_similar_dropped_cards: z.number().int().nonnegative().max(10_000).optional(),
      coach_answer_grace_dropped: z.number().int().nonnegative().max(10_000).optional(),
      coach_probe_settle_dropped: z.number().int().nonnegative().max(10_000).optional(),
      coach_exclusion_dropped: z.number().int().nonnegative().max(10_000).optional(),
      coach_secured_dropped: z.number().int().nonnegative().max(10_000).optional(),
      coach_phase_dropped: z.number().int().nonnegative().max(10_000).optional(),
      coach_anchor_dropped_nudges: z.number().int().nonnegative().max(10_000).optional(),
      coach_anchor_dropped_cards: z.number().int().nonnegative().max(10_000).optional(),
      coach_debounce_dropped_cards: z.number().int().nonnegative().max(10_000).optional(),
      // Guidance cards deferred to post-call advice by genre (Pass-2.3:
      // anticipate cards in builtin modes). Counts only, like every drop reason.
      coach_genre_dropped_cards: z.number().int().nonnegative().max(10_000).optional(),
      completed: z.boolean(),
      // Added later — optional so clients predating audio-channel health
      // still validate. Live stereo sessions only: sys_channel_silent=true
      // means the system-audio channel (remote party) carried no audio while
      // the founder's mic did, i.e. the other side was missing from the
      // transcript. sys_active_pct is the share of frames (0–100) the system
      // channel was active. Both content-free.
      sys_channel_silent: z.boolean().optional(),
      sys_active_pct: z.number().int().min(0).max(100).optional(),
      // Added later — optional for back-compat with clients predating this
      // field. Why the session ended: user_stop (manual), auto_stop (meeting
      // detector or a lost transcription stream), cap (4h hard-cap
      // watchdog), or orphan (Task 8: relaunch-time cleanup of a session
      // left "active" with no live process behind it).
      end_reason: z.enum(['user_stop', 'auto_stop', 'cap', 'orphan']).optional(),
      // Added with the Speechmatics diarization migration (2026-07) — all
      // optional for back-compat. Which provider transcribed the session,
      // whether a configured Speechmatics session degraded to Deepgram, and
      // the mic-evidence seat-pinning outcome (bool + seconds + count — no
      // labels, no content).
      transcription_provider: z.enum(['deepgram', 'speechmatics']).optional(),
      sm_fallback: z.boolean().optional(),
      // Distinct remote speakers from Speechmatics channel_and_speaker (the
      // system channel diarized). The earlier seat_pinned/seat_pin_seconds
      // fields belonged to the abandoned mono+pinning approach and were never
      // shipped; channel mode has no pin. Kept lenient for any straggler.
      remote_speaker_count: z.number().int().nonnegative().max(64).optional(),
      seat_pinned: z.boolean().optional(),
      seat_pin_seconds: z.number().int().nonnegative().max(86_400).optional(),
      // Mirrors session_started.is_practice — optional for old clients.
      is_practice: z.boolean().optional(),
      // Which macOS audio capture path ran the session (single-clock SCK +
      // streaming AEC3 vs the pre-existing VPIO/cpal path). Optional for
      // back-compat and absent on non-macOS/non-live clients.
      capture_path: z.enum(['synced_aec3', 'synced_aec3_headphone_bypass', 'legacy']).optional(),
    }),
  }),
  baseEvent.extend({
    type: z.literal('audit_generated'),
    attrs: z.object({
      duration_ms: z.number().int().nonnegative().max(600_000),
      model: shortCode,
      success: z.boolean(),
      // Optional for back-compat with clients predating manual
      // regeneration tracking. true = user re-ran the audit by hand.
      regenerated: z.boolean().optional(),
      // Pass 2 report routing — what the post-call classification decided.
      // All optional (older clients, custom-mode sessions, failures) and
      // all closed enums/bools; the classifier's free-text label and
      // reasoning never leave the device.
      classified_type: z
        .enum(['discovery', 'sales', 'fundraising', 'other', 'unclear', 'not_a_call'])
        .optional(),
      confidence: z.enum(['high', 'medium', 'low']).optional(),
      frame: z.enum(['typed', 'structural', 'not_a_call']).optional(),
      matched_live_mode: z.boolean().optional(),
      mode_overridden: z.boolean().optional(),
    }),
  }),
  baseEvent.extend({
    type: z.literal('ask_asked'),
    // Product-level counterpart to model_call_completed{surface:ask}: which
    // UI surface the ad-hoc ask came from and whether it answered. Never the
    // question or answer text.
    attrs: z.object({
      origin: z.enum(['pill', 'full', 'review']),
      success: z.boolean(),
    }),
  }),
  baseEvent.extend({
    type: z.literal('provider_error'),
    attrs: z.object({
      surface: z.enum(['transcribe', 'live_coach', 'guidance', 'audit', 'ask', 'classify', 'practice']),
      code: shortCode,
    }),
  }),
  baseEvent.extend({
    type: z.literal('settings_changed'),
    attrs: z.object({ key: shortCode, has_value: z.boolean() }),
  }),
  baseEvent.extend({
    type: z.literal('model_call_completed'),
    attrs: z.object({
      surface: z.enum(['transcribe', 'live_coach', 'guidance', 'audit', 'ask', 'classify', 'practice']),
      model: shortCode,
      prompt_tokens: z.number().int().nonnegative().max(2_000_000),
      completion_tokens: z.number().int().nonnegative().max(2_000_000),
      cached_tokens: z.number().int().nonnegative().max(2_000_000),
      latency_ms: z.number().int().nonnegative().max(600_000),
      success: z.boolean(),
    }),
  }),
  baseEvent.extend({
    type: z.literal('metrics_opt_out'),
    attrs: z.object({}),
  }),
  // ── Custom-mode lifecycle ──────────────────────────────────────
  // None of these carry the mode name or description — only the action
  // and a few numeric/boolean signals.
  baseEvent.extend({
    type: z.literal('custom_mode_compiled'),
    attrs: z.object({
      success: z.boolean(),
      latency_ms: z.number().int().nonnegative().max(600_000),
      source_count: z.number().int().nonnegative().max(100),
    }),
  }),
  baseEvent.extend({
    type: z.literal('custom_mode_saved'),
    // created=true on first save, false on an update to an existing mode.
    attrs: z.object({ created: z.boolean() }),
  }),
  baseEvent.extend({
    type: z.literal('custom_mode_shared'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    type: z.literal('custom_mode_imported'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    type: z.literal('onboarding_completed'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    type: z.literal('report_surface_opened'),
    // A collapsed post-call surface was expanded — the digest-first
    // report's "Deeper report" body, or the ask bar's history. mode is the
    // audit's mode slug for deeper_report and empty for surfaces that have
    // no mode (ask_history), so '' is a valid value, not a bug. A custom
    // mode reports `custom` — never the user-authored label.
    attrs: z.object({
      surface: z.enum(['deeper_report', 'ask_history']),
      mode: z.enum(['discovery', 'sales', 'fundraising', 'custom', 'flex', '']),
    }),
  }),
  baseEvent.extend({
    type: z.literal('audit_exported'),
    // format is a short slug we choose (e.g. transcript_md, audit_md,
    // audit_pdf). Loose-bounded like other client-chosen codes.
    attrs: z.object({ format: shortCode }),
  }),
  baseEvent.extend({
    type: z.literal('export_failed'),
    // Failure counterpart of audit_exported. format matches that event's
    // slugs; code is a fixed failure class the desktop chooses
    // (audit_missing, audit_parse_failed, pdf_render, fs_write, db, utf8,
    // not_copyable, unknown) — never an error message.
    attrs: z.object({ format: shortCode, code: shortCode }),
  }),
  baseEvent.extend({
    type: z.literal('followup_email_drafted'),
    // kind is a category we choose; the email body / custom intent text
    // is never sent — only whether a custom intent was supplied.
    attrs: z.object({ kind: shortCode, has_custom_intent: z.boolean() }),
  }),
  baseEvent.extend({
    type: z.literal('update_accepted'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    type: z.literal('update_downloaded'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    type: z.literal('update_installed'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    type: z.literal('update_failed'),
    // stage is a fixed enum the desktop chooses (which phase of the
    // in-place update failed) — never an upstream error message.
    attrs: z.object({ stage: z.enum(['check', 'download', 'install']) }),
  }),
  baseEvent.extend({
    type: z.literal('session_mode_switched'),
    attrs: z.object({
      mode_kind: z.enum(['discovery', 'sales', 'fundraising', 'general', 'custom']),
      custom_mode_id: z.string().min(1).max(64).optional(),
    }),
  }),
  baseEvent.extend({
    // The live selector (Pass 3) silently swapped a General session to a
    // detected coach. Closed enums + numbers only; per-attempt COGS rides
    // on model_call_completed{surface: classify}.
    type: z.literal('coach_auto_selected'),
    attrs: z.object({
      from_mode: z.enum(['discovery', 'sales', 'fundraising', 'general', 'custom']),
      to_mode: z.enum(['discovery', 'sales', 'fundraising', 'general', 'custom']),
      selection: z.enum(['curated', 'existing_custom', 'generated']),
      classified_type: z.enum([
        'discovery',
        'sales',
        'fundraising',
        'other',
        'unclear',
        'not_a_call',
      ]),
      confidence: z.enum(['high', 'medium', 'low']),
      elapsed_sec: z.number().int().nonnegative().max(86_400),
      classify_attempts: z.number().int().nonnegative().max(50),
      custom_mode_id: z.string().min(1).max(64).optional(),
      generation_latency_ms: z.number().int().nonnegative().max(600_000).optional(),
    }),
  }),
  baseEvent.extend({
    type: z.literal('google_calendar_connected'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    type: z.literal('google_calendar_disconnected'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    type: z.literal('calendar_reminder_shown'),
    // lead_seconds is a configured duration, not content. Capped at a day.
    attrs: z.object({ lead_seconds: z.number().int().nonnegative().max(86_400) }),
  }),
  baseEvent.extend({
    type: z.literal('calendar_connect_prompt_dismissed'),
    attrs: z.object({ permanent: z.boolean() }),
  }),
  baseEvent.extend({
    type: z.literal('upcoming_call_started'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    // Pre-call notes saved against an upcoming calendar event or in the
    // start-a-session picker. Counts/bools only — never the note text.
    type: z.literal('pre_call_notes_saved'),
    attrs: z.object({
      source: z.enum(['upcoming', 'start_flow']),
      chars: z.number().int().nonnegative().max(1_000_000),
      has_company: z.boolean(),
    }),
  }),
  baseEvent.extend({
    // A session started with prior-call history for the same company in
    // its coach prompts. Count only.
    type: z.literal('cross_call_context_injected'),
    attrs: z.object({
      prior_calls: z.number().int().nonnegative().max(1_000),
    }),
  }),
  baseEvent.extend({
    // The About-you onboarding step was completed. chars: 0 = skipped.
    type: z.literal('onboarding_founder_context_saved'),
    attrs: z.object({
      chars: z.number().int().nonnegative().max(1_000_000),
      has_name: z.boolean().optional(),
    }),
  }),
  baseEvent.extend({
    // A link was attached as call context, reported once the background
    // fetch + extraction settled. Enum only — never the URL or its host.
    type: z.literal('context_url_attached'),
    attrs: z.object({
      outcome: z.enum(['extracted', 'no_content', 'failed']),
    }),
  }),
  baseEvent.extend({
    // A call was started from a saved plan. Presence is the whole signal.
    type: z.literal('plan_call_started'),
    attrs: z.object({}),
  }),
  baseEvent.extend({
    // The cross-call Patterns page was opened. generated: false = served
    // from cache (no model calls). findings: 0 with total_calls > 0 is the
    // "opened it, saw nothing" case. Counts only — never a rule or quote.
    type: z.literal('trends_viewed'),
    attrs: z.object({
      generated: z.boolean(),
      duration_ms: z.number().int().nonnegative().max(3_600_000).optional(),
      total_calls: z.number().int().nonnegative().max(1_000_000),
      findings: z.number().int().nonnegative().max(1_000),
      moments: z.number().int().nonnegative().max(1_000),
    }),
  }),
  baseEvent.extend({
    // The founder opened the custom-mode builder from the Practice setup
    // screen. Presence is the whole signal, and the Rust side emits it as
    // a bare unit variant, so it carries no "attrs" key at all.
    type: z.literal('practice_create_mode_clicked'),
    attrs: z.object({}).optional(),
  }),
  baseEvent.extend({
    type: z.literal('session_resumed'),
    // source: resumed from the post-call report screen vs orphan recovery
    // at launch. elapsed_since_end_sec/prior_duration_sec/carried_utterances
    // are counts/durations only — never transcript content.
    attrs: z.object({
      source: z.enum(['report', 'orphan']),
      elapsed_since_end_sec: z.number().int().nonnegative().max(86_400),
      prior_duration_sec: z.number().int().nonnegative().max(86_400),
      carried_utterances: z.number().int().nonnegative().max(100_000),
    }),
  }),
  baseEvent.extend({
    // Cross-call memory was switched off for one upcoming call, or switched
    // back on. Event id and domain are deliberately absent.
    type: z.literal('counterpart_association_changed'),
    attrs: z.object({
      disabled: z.boolean(),
    }),
  }),
  baseEvent.extend({
    // The founder pulled a brief off their own site in Settings. Length and
    // outcome only, never the text or the host.
    type: z.literal('founder_website_context_fetched'),
    attrs: z.object({
      chars: z.number().int().nonnegative().max(1_000_000),
      ok: z.boolean(),
    }),
  }),
  baseEvent.extend({
    // The include-in-calls toggle was flipped.
    type: z.literal('founder_website_context_toggled'),
    attrs: z.object({
      enabled: z.boolean(),
    }),
  }),
]);

const batchSchema = z.object({
  events: z.array(eventSchema).min(1).max(100),
});

// Token-bucket rate limiter keyed by install_id. In-memory is fine for a
// single Fly machine; if we ever scale horizontally we'll move to a shared
// store. Limit is intentionally loose — the desktop client batches every
// 30s, so a healthy install will burn 1–3 tokens/min.
const RATE_CAPACITY = 120;
const RATE_REFILL_PER_SEC = 2;

interface Bucket {
  tokens: number;
  lastRefill: number;
}

function makeRateLimiter() {
  const buckets = new Map<string, Bucket>();
  return function take(installId: string, n: number): boolean {
    const now = Date.now();
    let b = buckets.get(installId);
    if (!b) {
      b = { tokens: RATE_CAPACITY, lastRefill: now };
      buckets.set(installId, b);
    }
    const elapsedSec = (now - b.lastRefill) / 1000;
    b.tokens = Math.min(RATE_CAPACITY, b.tokens + elapsedSec * RATE_REFILL_PER_SEC);
    b.lastRefill = now;
    if (b.tokens < n) return false;
    b.tokens -= n;
    return true;
  };
}

export function createTelemetryRoutes(deps: TelemetryRouteDeps): Hono {
  const { db, log } = deps;
  const app = new Hono();
  const rateLimit = makeRateLimiter();

  const insert = db.prepare(
    `INSERT INTO telemetry_events
       (id, install_id, event_type, app_version, os, os_version, client_ts, server_ts, attrs_json)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
  );

  app.post('/events', zValidator('json', batchSchema), (c) => {
    const { events } = c.req.valid('json');

    // Rate-limit on the first install_id in the batch (clients send a batch
    // from one install at a time). Reject the whole batch if over budget —
    // the client drops on failure rather than retrying. Zod's min(1)
    // guarantees events[0] exists; the non-null assertion is just for TS.
    const installId = events[0]!.install_id;
    if (!rateLimit(installId, events.length)) {
      log.warn({ installId, count: events.length }, 'telemetry rate-limit hit');
      return c.json({ error: 'rate_limited' }, 429);
    }

    const serverTs = Date.now();
    const tx = db.transaction((batch: typeof events) => {
      for (const ev of batch) {
        insert.run(
          generateId('tev'),
          ev.install_id,
          ev.type,
          ev.app_version,
          ev.os,
          ev.os_version ?? null,
          ev.client_ts,
          serverTs,
          // A bare Rust unit-variant event (e.g. practice_create_mode_clicked)
          // carries no "attrs" key at all, and its Zod entry marks attrs
          // optional to match, so default it here so attrs_json (NOT NULL)
          // always gets valid JSON instead of the literal string "undefined".
          JSON.stringify(ev.attrs ?? {}),
        );
      }
    });
    tx(events);

    return c.json({ accepted: events.length }, 202);
  });

  return app;
}
