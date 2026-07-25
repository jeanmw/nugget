import { useEffect, useMemo, useRef, useState, useCallback } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  askSession,
  clearSessionAutoCoach,
  dismissGuidanceCard,
  getAudit,
  getSession,
  resumeLiveSession,
  regenerateAudit,
  saveCustomMode,
  setWantedLive,
  updateSessionTitle,
} from "@/lib/ipc";
import { useActiveSession } from "@/context/ActiveSessionContext";
import type {
  Audit as AuditType,
  CompiledMode,
  GuidanceCardRow,
  SessionAskRow,
  SessionDetail,
} from "@/lib/types";
import AgendaList from "@/components/AgendaList";
import Button from "@/components/Button";
import CallSummarySection from "@/components/CallSummarySection";
import CoachingReport from "@/components/CoachingReport";
import CollapsibleSection from "@/components/CollapsibleSection";
import ExportMenu from "@/components/ExportMenu";
import FollowupEmailSection from "@/components/FollowupEmailSection";
import ModeBadge from "@/components/ModeBadge";
import GuidancePanel from "@/components/GuidancePanel";
import PageHeader from "@/components/PageHeader";
import Breadcrumb from "@/components/Breadcrumb";
import Sidebar from "@/components/Sidebar";
import Tabs, { type TabSpec } from "@/components/Tabs";
import {
  GuidanceMarginCard,
  guidanceTitle,
  NudgeMarginCard,
} from "@/components/TranscriptCards";
import {
  annotateNudgedLines,
  hasMultipleRemotes,
  isPositiveCoaching,
  numberedCounterpart,
  isContinuationLine,
  mergeParagraphs,
  type ReviewNudge,
  type TranscriptLine,
} from "@/lib/transcript";
import { formatTimestamp } from "@/lib/format";
import { useTranscriptTimestamps } from "@/lib/useTranscriptTimestamps";

const DEFAULT_SESSION_TITLE = "Untitled session";

const RESUMABLE_WINDOW_MS = 15 * 60 * 1000;

/** Whether the report screen should offer a "Resume call" button: the
 *  session must have actually ended (not still recording / not a planned
 *  session that never started) and the gap since it ended must be within
 *  the 15-minute resumable window the Rust `resume_live_session` command
 *  enforces (`fromOrphan = false` path — see ipc.ts). Practice sessions
 *  are never resumable — resume re-enters the live-call path, which
 *  cannot respawn the AI counterpart (mirrors `resume_eligible` in Rust). */
export function canResumeFromReport(
  status: string,
  endedAt: string | null,
  now: number,
  isPractice?: boolean,
): boolean {
  if (isPractice) return false;
  if (status !== "complete" || endedAt === null) return false;
  const endedAtMs = Date.parse(endedAt);
  if (Number.isNaN(endedAtMs)) return false;
  return now - endedAtMs <= RESUMABLE_WINDOW_MS;
}

/** Whether a loaded audit predates the session's most recent stop and is
 *  therefore stale. On a resumed session the DB holds an audit from each
 *  prior stop; `getAudit` returns the latest by `created_at`, so right
 *  after re-stopping a resumed call that "latest" row is the PREVIOUS
 *  stop's audit (generated before this stop's `endedAt`) while the current
 *  audit is still generating (~20s async). Treating it as stale lets the
 *  report show the loading state and wait for `session:audit_ready` rather
 *  than displaying an audit missing the resumed segment. A fresh call's
 *  audit is created ~20s AFTER its `endedAt`, so it is never stale. */
export function isAuditStale(
  auditCreatedAt: string,
  endedAt: string | null,
): boolean {
  if (endedAt === null) return false;
  const auditMs = Date.parse(auditCreatedAt);
  const endedMs = Date.parse(endedAt);
  if (Number.isNaN(auditMs) || Number.isNaN(endedMs)) return false;
  return auditMs < endedMs;
}

/** A coaching item the live rationing withheld, resurfaced as POST-CALL
 *  ADVICE: inline in the transcript at the moment it would have fired
 *  (clearly demarcated), plus an index list with click-to-scroll and the
 *  "I'd want this live" preference tap. */
type SuppressedItem = {
  kind: "nudge" | "guidance";
  id: number;
  emoji: string;
  title: string;
  text: string;
  tAnchor: number;
  evidenceQuote: string;
  wantedLive: boolean;
};

/** Only genuinely-withheld advice surfaces post-call: rate-limited
 *  ("cadence"), demo/wind-down-masked ("phase"), and genre-routed
 *  ("genre" — anticipate cards deliberately deferred from live in builtin
 *  modes, Pass-2.3) items. Duplicate-class drops (similar/anchor/secured —
 *  the system blocking a repeat) stay in the DB for tuning but never
 *  render: nobody needs to see that a duplicate was blocked (Pass-2.1
 *  feedback). */
const POST_CALL_ADVICE_REASONS = new Set(["cadence", "phase", "genre"]);

/** Inline post-call advice card: same gutter as live coaching, dashed to
 *  read as "this did NOT fire live", with the preference star. */
function PostCallAdviceCard({
  item,
  onWantedLive,
}: {
  item: SuppressedItem;
  onWantedLive: (item: SuppressedItem) => void;
}): JSX.Element {
  return (
    <div className="rounded-md border border-dashed border-text-muted/40 bg-surface-2/40 px-2.5 py-1.5 text-xs leading-snug">
      <div className="mb-0.5 flex items-center justify-between gap-2">
        <span className="text-[9px] font-semibold uppercase tracking-[0.14em] text-text-faint">
          Post-call advice
        </span>
        <button
          type="button"
          onClick={() => onWantedLive(item)}
          className={`shrink-0 rounded-full border px-1.5 py-0.5 text-[10px] leading-none transition-colors ${
            item.wantedLive
              ? "border-accent bg-accent/15 text-accent"
              : "border-border-subtle text-text-faint hover:text-text-muted"
          }`}
          title="Record that you'd want this during the call"
        >
          {item.wantedLive ? "★ Want it live" : "☆ I'd want this live"}
        </button>
      </div>
      <div className="mb-0.5 text-[11px] font-bold uppercase tracking-[0.14em] text-text-muted">
        {item.emoji} {item.title}
      </div>
      <div className="text-text-muted">{item.text}</div>
    </div>
  );
}

export default function ReviewSession(): JSX.Element {
  const navigate = useNavigate();
  const { id } = useParams<{ id: string }>();
  const { refresh: refreshActiveSession } = useActiveSession();

  const [lines, setLines] = useState<TranscriptLine[]>([]);
  const [showTimestamps, toggleTimestamps] = useTranscriptTimestamps();
  const [reviewNudges, setReviewNudges] = useState<ReviewNudge[]>([]);
  const [elapsed, setElapsed] = useState(0);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reviewData, setReviewData] = useState<SessionDetail | null>(null);

  const [title, setTitle] = useState<string>(DEFAULT_SESSION_TITLE);
  const [isEditingTitle, setIsEditingTitle] = useState(false);
  // "Save this coach" (generated-coach sessions): idle → saving → saved.
  const [coachSaveState, setCoachSaveState] = useState<
    "idle" | "saving" | "saved" | "error"
  >("idle");
  const [titleDraft, setTitleDraft] = useState<string>(DEFAULT_SESSION_TITLE);
  const titleInputRef = useRef<HTMLInputElement>(null);

  const [guidanceCards, setGuidanceCards] = useState<GuidanceCardRow[]>([]);
  const [suppressedItems, setSuppressedItems] = useState<SuppressedItem[]>([]);
  const [asks, setAsks] = useState<SessionAskRow[]>([]);
  /** Gates the audit-only options in the ExportMenu. */
  const [hasAudit, setHasAudit] = useState(false);
  /** The loaded audit — drives the CallSummarySection on the review page. */
  const [audit, setAudit] = useState<AuditType | null>(null);
  /** True while audit generation is in progress (immediately after Stop). */
  const [summaryLoading, setSummaryLoading] = useState(false);
  /** Set when session:audit_skipped fires — no transcript to summarize
   *  (the only skip reason post-Pass-2; every session with content gets
   *  a report). */
  const [summarySkipped, setSummarySkipped] = useState(false);
  /** Set when session:audit_failed fires — surface error + retry in UI. */
  const [auditError, setAuditError] = useState<string | null>(null);

  /** True while resumeLiveSession is in flight, so the button can show a
   *  busy state and avoid a double-click double-resume. */
  const [isResuming, setIsResuming] = useState(false);
  /** Set when resumeLiveSession rejects (e.g. the 15-minute window lapsed
   *  between render and click) — surfaced next to the button. */
  const [resumeError, setResumeError] = useState<string | null>(null);

  /** Transcript-line index currently highlighted because the user clicked
   *  a nudge in review. Cleared by a timeout so the pulse is brief. */
  const [highlightedLineIdx, setHighlightedLineIdx] = useState<number | null>(
    null,
  );
  const highlightTimeoutRef = useRef<ReturnType<typeof setTimeout>>();
  // Panel starts closed by default — the count badge on the tab signals
  // "there's stuff in here".
  const [isGuidanceOpen, setIsGuidanceOpen] = useState(false);

  const scrollRef = useRef<HTMLDivElement>(null);

  // Load session data from SQLite on mount.
  useEffect(() => {
    if (!id) return;

    setSessionId(id);

    // Resolve session + audit together so we can decide whether the audit
    // is in-flight (just-stopped session, no audit yet) and show a loading
    // state until session:audit_ready / _skipped / _failed lands.
    let cancelled = false;

    Promise.all([
      getSession(id).catch((e) => {
        if (!cancelled) setError(String(e));
        return null;
      }),
      getAudit(id).catch(() => null),
    ]).then(([data, auditData]) => {
      if (cancelled || !data) return;

      setReviewData(data);
      setTitle(data.title || DEFAULT_SESSION_TITLE);
      // Suppressed rows exist for the "suppressed moments" section only —
      // they never annotate the transcript or join the live lists.
      const liveData = {
        ...data,
        nudges: data.nudges.filter((n) => !n.suppressed),
        guidance: (data.guidance ?? []).filter((g) => !g.suppressed),
      };
      setLines(annotateNudgedLines(liveData));
      setReviewNudges(
        liveData.nudges.map((n) => ({
          id: n.id,
          emoji: n.emoji,
          label: n.label ?? "",
          text: n.text,
          severity: n.severity,
          rule: n.rule,
          evidenceQuote: n.evidenceQuote,
          tAnchor: n.tAnchor,
          nudgeType: n.nudgeType ?? null,
        })),
      );
      setGuidanceCards(liveData.guidance);
      setSuppressedItems(
        [
          ...data.nudges
            .filter((n) => n.suppressed && POST_CALL_ADVICE_REASONS.has(n.suppressed))
            .map((n) => ({
              kind: "nudge" as const,
              id: n.id,
              emoji: n.emoji,
              title: n.label?.trim() || "Nudge",
              text: n.text,
              tAnchor: n.tAnchor,
              evidenceQuote: n.evidenceQuote,
              wantedLive: n.wantedLive ?? false,
            })),
          ...(data.guidance ?? [])
            .filter((g) => g.suppressed && POST_CALL_ADVICE_REASONS.has(g.suppressed))
            .map((g) => ({
              kind: "guidance" as const,
              id: g.id,
              emoji: g.emoji,
              title: guidanceTitle(g),
              text: g.text,
              tAnchor: g.tAnchor,
              evidenceQuote: g.evidenceQuote,
              wantedLive: g.wantedLive ?? false,
            })),
        ].sort((a, b) => a.tAnchor - b.tAnchor),
      );
      setAsks(data.asks ?? []);
      setElapsed(data.durationSec);

      // A resumed session carries an audit from each prior stop; ignore one
      // that predates this stop (still-generating current audit) so we don't
      // show a report missing the resumed segment. session:audit_ready
      // delivers the fresh one.
      if (auditData && !isAuditStale(auditData.createdAt, data.endedAt)) {
        setAudit(auditData);
        setHasAudit(true);
      } else {
        setHasAudit(false);
        // Session is complete but the current audit hasn't materialized
        // yet (never generated, or the latest on disk is a stale pre-resume
        // one — see isAuditStale above). Practice sessions skip background
        // generation (generate-on-view), so the Summary tab must TRIGGER
        // generation itself — otherwise sitting on Summary spins forever
        // and only opening the Coaching tab (which does generate-on-view)
        // ever kicks it off. Mirror CoachingReport: if there's a
        // transcript, start generation now; the backend dedupes a
        // concurrent generation via its in-flight guard, and
        // session:audit_ready / _skipped / _failed settles the state.
        if (data.status === "complete") {
          setSummaryLoading(true);
          const hasTranscript = data.utterances.some((u) => u.isFinal);
          if (hasTranscript) {
            regenerateAudit(id)
              .then((generated) => {
                if (cancelled) return;
                setAudit(generated);
                setHasAudit(true);
                setSummaryLoading(false);
              })
              .catch((err) => {
                if (cancelled) return;
                // Another surface is already generating — the shared
                // session:audit_ready listener will deliver the result.
                if (String(err).includes("generation_in_flight")) return;
                setSummaryLoading(false);
                setAuditError(String(err));
              });
          } else {
            setSummaryLoading(false);
            setSummarySkipped(true);
          }
        }
      }
    });

    return () => {
      cancelled = true;
    };
  }, [id]);

  // Listen for audit terminal events in all modes.
  useEffect(() => {
    if (!sessionId) return;
    const unlisteners: UnlistenFn[] = [];

    listen<{ session_id: string; audit: AuditType }>(
      "session:audit_ready",
      (event) => {
        if (event.payload.session_id === sessionId) {
          setAudit(event.payload.audit);
          setHasAudit(true);
          setSummaryLoading(false);
        }
      },
    ).then((u) => unlisteners.push(u));

    listen<{ session_id: string; reason: string }>(
      "session:audit_skipped",
      (event) => {
        if (event.payload.session_id === sessionId) {
          setSummaryLoading(false);
          setSummarySkipped(true);
        }
      },
    ).then((u) => unlisteners.push(u));

    listen<{ session_id: string; reason: string }>(
      "session:audit_failed",
      (event) => {
        if (event.payload.session_id === sessionId) {
          setSummaryLoading(false);
          setAuditError(event.payload.reason);
        }
      },
    ).then((u) => unlisteners.push(u));

    return () => {
      unlisteners.forEach((u) => u());
    };
  }, [sessionId]);

  // (Live-only effects — file session start, live event listeners, demo
  // nudge gating, agenda hydration, auto-scroll — moved to LiveSession.)

  const handleScroll = useCallback(() => {
    /* no-op in review */
  }, []);

  const beginEditTitle = useCallback(() => {
    setTitleDraft(title);
    setIsEditingTitle(true);
    // Focus + select once the input mounts.
    requestAnimationFrame(() => {
      titleInputRef.current?.focus();
      titleInputRef.current?.select();
    });
  }, [title]);

  const commitTitle = useCallback(async () => {
    const next = titleDraft.trim();
    setIsEditingTitle(false);
    if (!next || next === title || !sessionId) {
      setTitleDraft(title);
      return;
    }
    const previous = title;
    setTitle(next);
    try {
      await updateSessionTitle(sessionId, next);
    } catch (e) {
      // Revert on failure — the Home list would otherwise disagree with the header.
      setTitle(previous);
      console.error("failed to update session title", e);
    }
  }, [titleDraft, title, sessionId]);

  const cancelEditTitle = useCallback(() => {
    setTitleDraft(title);
    setIsEditingTitle(false);
  }, [title]);

  /** Persist the live-generated coach as a real custom mode (backend +
   *  local cache via the existing save flow), then null the session's
   *  stored rulebook so the affordance doesn't offer duplicate saves. */
  const handleSaveGeneratedCoach = useCallback(async () => {
    if (!reviewData?.autoCoachJson || !sessionId) return;
    setCoachSaveState("saving");
    try {
      const parsed = JSON.parse(reviewData.autoCoachJson) as {
        compiled: CompiledMode;
        description: string;
      };
      await saveCustomMode(parsed.compiled, parsed.description);
      await clearSessionAutoCoach(sessionId);
      setReviewData((prev) =>
        prev ? { ...prev, autoCoachJson: null } : prev,
      );
      setCoachSaveState("saved");
    } catch (e) {
      console.error("failed to save generated coach", e);
      setCoachSaveState("error");
    }
  }, [reviewData, sessionId]);

  /** Display-side segmented transcript: stitch the granular utterances into
   *  readable paragraphs instead of one wall of text. A new paragraph starts
   *  on a speaker change, a pause past PARA_PAUSE_SEC (a natural beat), or once
   *  the current paragraph would run past SEG_SOFT_CHARS (so a pause-less
   *  monologue still breaks). Raw `lines` stays granular for coach windowing,
   *  nudge anchoring, and DB writes — this is purely a rendering concern. Each
   *  paragraph carries the earliest t_start, the latest t_end, OR-joined nudged
   *  flag, and the concatenated text, so timestamp-based nudge anchoring still
   *  maps each nudge to the exact paragraph it's about. */
  const mergedLines = useMemo<TranscriptLine[]>(
    () => mergeParagraphs(lines),
    [lines],
  );

  /** Given a nudge's anchor timestamp and/or evidence quote, find the
   *  merged-bubble index most likely to be the one it's about. Used by
   *  the review click-to-jump and (indirectly) by the nudged ring styling. */
  const findLineForNudge = useCallback(
    (tAnchor: number, evidenceQuote: string): number => {
      if (mergedLines.length === 0) return -1;
      if (tAnchor > 0) {
        const containing = mergedLines.findIndex(
          (l) =>
            l.is_final &&
            l.t_start <= tAnchor &&
            tAnchor <= l.t_end + 0.05,
        );
        if (containing >= 0) return containing;
        let bestIdx = -1;
        let bestDelta = Infinity;
        mergedLines.forEach((l, i) => {
          if (!l.is_final) return;
          const d = Math.abs(l.t_end - tAnchor);
          if (d < bestDelta) {
            bestDelta = d;
            bestIdx = i;
          }
        });
        return bestIdx;
      }
      const quote = evidenceQuote?.toLowerCase() ?? "";
      if (!quote) return -1;
      const needle = quote.slice(0, 30);
      for (let i = mergedLines.length - 1; i >= 0; i--) {
        if (mergedLines[i]!.text.toLowerCase().includes(needle)) return i;
      }
      return -1;
    },
    [mergedLines],
  );

  /** Group every known nudge by the merged-line index it anchors to, so
   *  the renderer can drop a persistent card in the right gutter next
   *  to its evidence. Anchor logic is shared with findLineForNudge. */
  const nudgesByLineIdx = useMemo(() => {
    const m = new Map<number, ReviewNudge[]>();
    for (const n of reviewNudges) {
      const idx = findLineForNudge(n.tAnchor, n.evidenceQuote);
      if (idx < 0) continue;
      const list = m.get(idx) ?? [];
      list.push(n);
      m.set(idx, list);
    }
    return m;
  }, [reviewNudges, findLineForNudge]);

  /** Active (non-dismissed) guidance cards grouped by the merged-line
   *  index they anchor to. Dismissed cards stay in the GuidancePanel
   *  history but vanish from the gutter so the right margin doesn't
   *  accumulate dead cards across a long call. */
  const guidanceByLineIdx = useMemo(() => {
    const m = new Map<number, GuidanceCardRow[]>();
    for (const c of guidanceCards) {
      if (c.dismissed) continue;
      const idx = findLineForNudge(c.tAnchor, c.evidenceQuote);
      if (idx < 0) continue;
      const list = m.get(idx) ?? [];
      list.push(c);
      m.set(idx, list);
    }
    return m;
  }, [guidanceCards, findLineForNudge]);

  /** Post-call advice grouped by the merged-line index it would have
   *  anchored to live — rendered inline in the same gutter, demarcated
   *  as not-fired-live. */
  const suppressedByLineIdx = useMemo(() => {
    const m = new Map<number, SuppressedItem[]>();
    for (const s of suppressedItems) {
      const idx = findLineForNudge(s.tAnchor, s.evidenceQuote);
      if (idx < 0) continue;
      const list = m.get(idx) ?? [];
      list.push(s);
      m.set(idx, list);
    }
    return m;
  }, [suppressedItems, findLineForNudge]);

  const scrollToLine = useCallback((idx: number) => {
    if (idx < 0) return;
    const el = document.getElementById(`transcript-line-${idx}`);
    if (!el) return;
    el.scrollIntoView({ block: "center", behavior: "smooth" });
    setHighlightedLineIdx(idx);
    if (highlightTimeoutRef.current) clearTimeout(highlightTimeoutRef.current);
    highlightTimeoutRef.current = setTimeout(
      () => setHighlightedLineIdx(null),
      3800,
    );
  }, []);

  /** Toggle the "I'd have wanted this live" preference tap on a
   *  suppressed item — optimistic local flip, persisted via IPC. */
  const handleWantedLive = useCallback((item: SuppressedItem) => {
    const next = !item.wantedLive;
    setSuppressedItems((prev) =>
      prev.map((s) =>
        s.kind === item.kind && s.id === item.id
          ? { ...s, wantedLive: next }
          : s,
      ),
    );
    void setWantedLive(item.kind, item.id, next).catch((e) => {
      console.error("failed to persist wanted-live flag", e);
    });
  }, []);

  /** Jump to a transcript line from the Nudge History. Already on the
   *  Transcript tab when this is called (the nudge history list lives
   *  there), so just scroll to the target. */
  const handleNudgeJump = useCallback(
    (nudge: ReviewNudge) => {
      const idx = findLineForNudge(nudge.tAnchor, nudge.evidenceQuote);
      scrollToLine(idx);
    },
    [findLineForNudge, scrollToLine],
  );

  const handleGuidanceJump = useCallback(
    (card: GuidanceCardRow) => {
      const idx = findLineForNudge(card.tAnchor, card.evidenceQuote);
      scrollToLine(idx);
    },
    [findLineForNudge, scrollToLine],
  );

  const coachingHistory = useMemo(() => {
    const nudges = reviewNudges.map((nudge, i) => ({
      kind: "nudge" as const,
      key: `nudge-${i}-${nudge.tAnchor}`,
      tAnchor: nudge.tAnchor,
      nudge,
    }));
    const guidance = guidanceCards.map((card) => ({
      kind: "guidance" as const,
      key: `guidance-${card.id}`,
      tAnchor: card.tAnchor,
      card,
    }));
    return [...nudges, ...guidance].sort((a, b) => a.tAnchor - b.tAnchor);
  }, [guidanceCards, reviewNudges]);

  const handleAsk = useCallback(
    async (question: string) => {
      if (!sessionId) throw new Error("no active session");
      const row = await askSession({
        sessionId,
        question,
        origin: "review",
      });
      setAsks((prev) => [...prev, row]);
    },
    [sessionId],
  );

  const handleDismissGuidance = useCallback(
    async (cardId: number) => {
      // Optimistic: hide immediately so the animation runs even if the IPC is slow.
      setGuidanceCards((prev) =>
        prev.map((c) => (c.id === cardId ? { ...c, dismissed: true } : c)),
      );
      try {
        await dismissGuidanceCard(cardId);
      } catch (e) {
        // Revert on failure so the card isn't lost.
        setGuidanceCards((prev) =>
          prev.map((c) => (c.id === cardId ? { ...c, dismissed: false } : c)),
        );
        console.error("failed to dismiss guidance card", e);
      }
    },
    [],
  );

  // Stable identity: passed to CoachingReport's onAuditReady. An inline arrow
  // here re-runs CoachingReport's load/generate effect on every parent render,
  // cancelling an in-flight regenerate and orphaning its terminal state — which
  // is how a failed audit could leave the report spinning forever.
  const handleCoachingAuditReady = useCallback((a: AuditType | null) => {
    if (a) {
      setAudit(a);
      setHasAudit(true);
      setSummaryLoading(false);
    }
  }, []);

  const handleResume = useCallback(async () => {
    if (!sessionId) return;
    setIsResuming(true);
    setResumeError(null);
    try {
      await resumeLiveSession(sessionId, false);
      await refreshActiveSession();
      navigate(`/session/${sessionId}?sid=${sessionId}`);
    } catch (e) {
      setResumeError(String(e));
      setIsResuming(false);
    }
  }, [sessionId, refreshActiveSession, navigate]);

  const minutes = Math.floor(elapsed / 60);
  const seconds = elapsed % 60;

  if (error) {
    return (
      <div className="flex min-h-screen flex-col items-center justify-center bg-surface-0 px-8">
        <div className="max-w-md text-center">
          <h2 className="text-lg font-medium text-text-primary">Session error</h2>
          <p className="mt-2 text-sm text-signal-error">{error}</p>
          <Button size="sm" variant="secondary" className="mt-6" onClick={() => navigate("/")}>
            Back to home
          </Button>
        </div>
      </div>
    );
  }

  if (!reviewData) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-surface-0">
        <p className="text-sm text-text-faint">Loading session...</p>
      </div>
    );
  }

  // ── Transcript lines shared renderer (used inside CollapsibleSection) ──
  const multiRemote = hasMultipleRemotes(mergedLines);
  const transcriptContent = (
    <div>
      {mergedLines.length === 0 && (
        <div className="py-8 text-center text-sm text-text-faint">
          No transcript data for this session.
        </div>
      )}
      {mergedLines.map((line, i) => {
        const lineNudges = nudgesByLineIdx.get(i) ?? [];
        const lineGuidance = guidanceByLineIdx.get(i) ?? [];
        const lineSuppressed = suppressedByLineIdx.get(i) ?? [];
        const hasGutter =
          lineNudges.length > 0 || lineGuidance.length > 0 || lineSuppressed.length > 0;
        // Group a speaker's paragraphs under one label: continuation
        // paragraphs (same speaker as the line above) drop the avatar + name
        // and sit tight beneath the first, so a long turn reads as grouped
        // paragraphs rather than repeated headers.
        const prevLine = i > 0 ? mergedLines[i - 1]! : null;
        const isContinuation = isContinuationLine(prevLine, line);
        return (
          <div
            key={i}
            id={`transcript-line-${i}`}
            className={`grid gap-2 lg:grid-cols-[minmax(0,1fr)_15rem] lg:gap-5 ${
              i === 0 ? "" : isContinuation ? "mt-1" : "mt-4"
            }`}
          >
            <div
              className={`flex gap-3 rounded-lg px-3 transition-all duration-300 ${
                isContinuation ? "py-1" : "py-2"
              } ${
                highlightedLineIdx === i
                  ? "bg-accent/25 ring-2 ring-accent shadow-[0_0_0_6px_rgba(230,242,104,0.18)]"
                  : line.nudged
                    ? "border-l-2 border-signal-warn bg-signal-warn/10"
                    : ""
              }`}
            >
              {isContinuation ? (
                <div className="h-6 w-6 flex-shrink-0" aria-hidden />
              ) : (
                <div
                  className={`mt-1 h-6 w-6 flex-shrink-0 rounded-full text-center text-[10px] font-bold leading-6 ${
                    line.speaker === "founder"
                      ? "bg-accent/20 text-accent"
                      : line.speaker === "prospect"
                        ? "bg-surface-2 text-text-faint"
                        : "bg-surface-1 text-text-faint"
                  }`}
                >
                  {line.speaker === "founder"
                    ? "Y"
                    : line.speaker === "prospect"
                      ? multiRemote && line.remoteLabel != null
                        ? String(line.remoteLabel)
                        : "T"
                      : "?"}
                </div>
              )}
              <div className="min-w-0">
                {!isContinuation && (
                  <div className="text-[10px] uppercase tracking-widest text-text-faint">
                    {line.speaker === "founder"
                      ? "You"
                      : line.speaker === "prospect"
                        ? numberedCounterpart("Them", line.remoteLabel, multiRemote)
                        : "Unknown"}
                    {showTimestamps && (
                      <span className="ml-2 normal-case tracking-normal tabular-nums text-text-faint/80">
                        {formatTimestamp(line.t_start)}
                      </span>
                    )}
                  </div>
                )}
                <p
                  title={formatTimestamp(line.t_start)}
                  className={`text-sm leading-relaxed ${
                    isContinuation ? "" : "mt-0.5"
                  } ${
                    line.is_final ? "text-text-primary" : "text-text-muted italic"
                  }`}
                >
                  {line.text}
                </p>
              </div>
            </div>
            {hasGutter && (
              <aside className="space-y-1.5 lg:pt-1">
                {lineNudges.map((nudge, k) => (
                  <NudgeMarginCard key={`n${k}`} nudge={nudge} />
                ))}
                {lineGuidance.map((card) => (
                  <GuidanceMarginCard key={`g${card.id}`} card={card} />
                ))}
                {lineSuppressed.map((item) => (
                  <PostCallAdviceCard
                    key={`s-${item.kind}-${item.id}`}
                    item={item}
                    onWantedLive={handleWantedLive}
                  />
                ))}
              </aside>
            )}
          </div>
        );
      })}
    </div>
  );

  // Active session id for components — review uses the route param.
  const activeSessionId = sessionId ?? id ?? "";

  if (reviewData !== null) {
    const finalCount = mergedLines.filter((l) => l.is_final).length;

    // The first item from the audit's "Ask next time" list (or, for
    // custom modes, "Do next time"), falling back to the first missed
    // follow-up — whichever exists — is the always-visible Recommended
    // Next Action surfaced in the sidebar's pinned slot.
    const recommendedAction =
      (audit?.mode === "custom" || audit?.mode === "flex"
        ? audit.recommendedNextSteps?.[0]
        : audit?.recommendedNextQuestions?.[0]) ??
      (audit?.mode === "discovery" ? audit.missedFollowups?.[0]?.prompt : null) ??
      (audit?.mode === "flex" ? audit.callSummary?.nextSteps?.[0] : null) ??
      null;

    const summaryTab: TabSpec = {
      id: "summary",
      label: "Summary",
      content: (
        <div className="px-8 py-8">
          <div className="mx-auto max-w-3xl">
            <CallSummarySection
              audit={audit}
              loading={summaryLoading}
              skipped={summarySkipped}
              auditError={auditError}
              sessionId={activeSessionId}
              onAuditRegenerated={(newAudit) => {
                setAudit(newAudit);
                setHasAudit(true);
                setAuditError(null);
              }}
              onRetryAudit={() => setAuditError(null)}
            />
            {reviewData.callPlan.length > 0 && (
              <div className="mt-10">
                <CollapsibleSection
                  title="Agenda"
                  preview={`${reviewData.callPlan.length} questions`}
                >
                  <AgendaList questions={reviewData.callPlan} />
                </CollapsibleSection>
              </div>
            )}
          </div>
        </div>
      ),
    };

    const coachingTab: TabSpec = {
      id: "coaching",
      label: "Coaching report",
      content: (
        <div className="bg-surface-0">
          <CoachingReport
            sessionId={activeSessionId}
            onAuditReady={handleCoachingAuditReady}
          />
        </div>
      ),
    };

    const transcriptTab: TabSpec = {
      id: "transcript",
      label: "Transcript",
      badge: finalCount > 0 ? (
        <span className="rounded-full bg-surface-2 px-2 py-0.5 text-[10px] text-text-faint">
          {finalCount}
        </span>
      ) : null,
      content: (
        <div className="px-8 py-8">
          <div className="mx-auto max-w-4xl">
            <div className="mb-4 flex justify-end">
              <button
                type="button"
                onClick={toggleTimestamps}
                aria-pressed={showTimestamps}
                className={`rounded-full border px-3 py-1 text-[11px] transition-colors ${
                  showTimestamps
                    ? "border-border-subtle bg-surface-2 text-text-muted"
                    : "border-border-subtle bg-transparent text-text-faint hover:text-text-muted"
                }`}
                title={
                  showTimestamps ? "Hide timestamps" : "Show timestamps"
                }
              >
                ⏱ Timestamps {showTimestamps ? "on" : "off"}
              </button>
            </div>
            {transcriptContent}
            {coachingHistory.length > 0 && (
              <div className="mt-10">
                <CollapsibleSection
                  title="Coaching history"
                  preview={`${coachingHistory.length} cards`}
                >
                  <div className="space-y-3">
                    {coachingHistory.map((item) => {
                      if (item.kind === "guidance") {
                        const card = item.card;
                        return (
                          <button
                            key={item.key}
                            type="button"
                            onClick={() => handleGuidanceJump(card)}
                            className="flex w-full items-start gap-3 rounded-xl border border-accent/20 bg-accent/5 px-5 py-4 text-left transition-colors hover:bg-accent/10"
                            title="Jump to the moment in the transcript"
                          >
                            <span className="text-2xl leading-none">{card.emoji}</span>
                            <div className="flex-1">
                              <span className="mb-0.5 block text-[10px] uppercase tracking-[0.14em] text-text-faint">
                                Guidance
                              </span>
                              <div className="text-sm font-medium text-accent">
                                {card.text}
                              </div>
                              {card.evidenceQuote && (
                                <p className="mt-1 text-xs italic text-text-muted">
                                  &ldquo;{card.evidenceQuote}&rdquo;
                                </p>
                              )}
                            </div>
                          </button>
                        );
                      }

                      const nudge = item.nudge;
                      return (
                        <button
                          key={item.key}
                          type="button"
                          onClick={() => handleNudgeJump(nudge)}
                          className={`flex w-full items-start gap-3 rounded-xl border px-5 py-4 text-left transition-colors ${
                            isPositiveCoaching(nudge)
                              ? "border-accent/20 bg-accent/5 hover:bg-accent/10"
                              : "border-signal-warn/20 bg-signal-warn/5 hover:bg-signal-warn/10"
                          }`}
                          title="Jump to the moment in the transcript"
                        >
                          <span className="text-2xl leading-none">{nudge.emoji}</span>
                          <div className="flex-1">
                            {nudge.label && (
                              <span className="mb-0.5 block text-[10px] uppercase tracking-[0.14em] text-text-faint">
                                {nudge.label}
                              </span>
                            )}
                            <div
                              className={`text-sm font-medium ${
                                isPositiveCoaching(nudge)
                                  ? "text-accent"
                                  : "text-signal-warn"
                              }`}
                            >
                              {nudge.text}
                            </div>
                            {nudge.evidenceQuote && (
                              <p className="mt-1 text-xs italic text-text-muted">
                                &ldquo;{nudge.evidenceQuote}&rdquo;
                              </p>
                            )}
                            <p className="mt-1 text-[10px] text-text-faint">
                              {nudge.rule.replace(/_/g, " ")}
                            </p>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </CollapsibleSection>
              </div>
            )}
            {suppressedItems.length > 0 && (
              <div className="mt-6">
                <CollapsibleSection
                  title="Post-call advice"
                  preview={`${suppressedItems.length} for after the call`}
                >
                  <p className="mb-3 text-xs text-text-muted">
                    Advice Nugget saved for after the call — it also appears
                    in the transcript where it would have fired. Click an
                    item to jump there; tap the star on anything you&rsquo;d
                    want live.
                  </p>
                  <div className="space-y-2">
                    {suppressedItems.map((item) => {
                      const lineIdx = findLineForNudge(
                        item.tAnchor,
                        item.evidenceQuote,
                      );
                      const jumpable = lineIdx >= 0;
                      return (
                      <div
                        key={`${item.kind}-${item.id}`}
                        role={jumpable ? "button" : undefined}
                        tabIndex={jumpable ? 0 : undefined}
                        onClick={jumpable ? () => scrollToLine(lineIdx) : undefined}
                        onKeyDown={
                          jumpable
                            ? (e) => {
                                // Only the row itself — a bubbled Enter from
                                // the star button must keep its own action.
                                if (
                                  e.target === e.currentTarget &&
                                  (e.key === "Enter" || e.key === " ")
                                ) {
                                  e.preventDefault();
                                  scrollToLine(lineIdx);
                                }
                              }
                            : undefined
                        }
                        className={`flex items-start gap-3 rounded-xl border border-dashed border-border-subtle bg-surface-2/50 px-4 py-3 transition-colors ${
                          jumpable ? "cursor-pointer hover:bg-surface-2" : ""
                        }`}
                      >
                        <span className="text-xl leading-none opacity-70">
                          {item.emoji}
                        </span>
                        <div className="flex-1">
                          <span className="mb-0.5 block text-[11px] font-bold uppercase tracking-[0.14em] text-text-muted">
                            {item.title}
                          </span>
                          <div className="text-sm text-text-muted">
                            {item.text}
                          </div>
                        </div>
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            handleWantedLive(item);
                          }}
                          className={`shrink-0 rounded-full border px-2.5 py-1 text-[11px] transition-colors ${
                            item.wantedLive
                              ? "border-accent bg-accent/15 text-accent"
                              : "border-border-subtle text-text-faint hover:text-text-muted"
                          }`}
                          title="Record that you'd want this during the call"
                        >
                          {item.wantedLive ? "★ Want it live" : "☆ I'd want this live"}
                        </button>
                      </div>
                      );
                    })}
                  </div>
                </CollapsibleSection>
              </div>
            )}
          </div>
        </div>
      ),
    };

    const emailTab: TabSpec = {
      id: "email",
      label: "Follow-up email",
      content: (
        <div className="px-8 py-8">
          <div className="mx-auto max-w-3xl">
            <FollowupEmailSection
              sessionId={activeSessionId}
              nextSteps={audit?.callSummary?.nextSteps}
              mode={reviewData.mode}
              audit={audit}
            />
          </div>
        </div>
      ),
    };

    return (
      <>
        <PageHeader
          title={
            isEditingTitle ? (
              <input
                ref={titleInputRef}
                value={titleDraft}
                onChange={(e) => setTitleDraft(e.target.value)}
                onBlur={() => void commitTitle()}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    void commitTitle();
                  } else if (e.key === "Escape") {
                    e.preventDefault();
                    cancelEditTitle();
                  }
                }}
                maxLength={200}
                className="min-w-0 w-full truncate rounded bg-surface-1 px-2 py-1 font-display text-2xl font-bold text-text-primary outline-none ring-1 ring-accent/40 focus:ring-accent"
                aria-label="Session title"
              />
            ) : (
              <button
                type="button"
                onClick={beginEditTitle}
                title="Click to rename"
                className="-mx-2 truncate rounded px-2 py-1 text-left transition-colors hover:bg-surface-1"
              >
                {title}
              </button>
            )
          }
          leading={
            <Breadcrumb
              items={[
                { label: "Home", to: "/" },
                { label: "Calls", to: "/sessions" },
              ]}
            />
          }
          subtitle={
            <span className="inline-flex items-center gap-2">
              <span className="h-1.5 w-1.5 rounded-full bg-text-faint" />
              <span>Review</span>
              <span aria-hidden="true">·</span>
              <span className="font-mono">
                {String(minutes).padStart(2, "0")}:{String(seconds).padStart(2, "0")}
              </span>
              <span aria-hidden="true">·</span>
              <ModeBadge
                mode={reviewData.mode}
                autoLabel={reviewData.autoCoachLabel}
              />
              {reviewData.autoCoachJson && coachSaveState !== "saved" && (
                <button
                  type="button"
                  disabled={coachSaveState === "saving"}
                  onClick={() => void handleSaveGeneratedCoach()}
                  title="This call was coached by a mode built live on the call. Save it to reuse and edit it."
                  className="inline-flex items-center rounded-full bg-accent/15 px-2 py-0.5 text-[10px] font-medium uppercase tracking-wide text-accent transition-colors hover:bg-accent/25 disabled:opacity-60"
                >
                  {coachSaveState === "saving"
                    ? "Saving…"
                    : coachSaveState === "error"
                      ? "Retry save"
                      : "Save this coach"}
                </button>
              )}
              {coachSaveState === "saved" && (
                <button
                  type="button"
                  onClick={() => navigate("/modes")}
                  className="inline-flex items-center rounded-full bg-surface-2 px-2 py-0.5 text-[10px] font-medium uppercase tracking-wide text-text-secondary transition-colors hover:text-text-primary"
                >
                  Saved — edit in Modes
                </button>
              )}
            </span>
          }
          actions={
            <div className="flex items-center gap-2">
              {canResumeFromReport(
                reviewData.status,
                reviewData.endedAt,
                Date.now(),
                reviewData.isPractice,
              ) && (
                <div className="flex items-center gap-2">
                  {resumeError && (
                    <span className="text-xs text-signal-error">{resumeError}</span>
                  )}
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={isResuming}
                    onClick={() => void handleResume()}
                  >
                    {isResuming ? "Resuming..." : "Resume call"}
                  </Button>
                </div>
              )}
              <ExportMenu
                sessionId={activeSessionId}
                sessionTitle={title}
                hasAudit={hasAudit}
                variant="secondary"
              />
            </div>
          }
        />

        <div className="flex" ref={scrollRef} onScroll={handleScroll}>
          <main className="min-w-0 flex-1 bg-surface-0">
            <Tabs
              tabs={[summaryTab, coachingTab, transcriptTab, emailTab]}
              defaultTabId="summary"
            />
          </main>
          <Sidebar
            title="Coaching"
            pinned={
              recommendedAction ? (
                <div>
                  <div className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                    Recommended next action
                  </div>
                  <p className="mt-1 text-sm leading-snug text-text-primary">
                    {recommendedAction}
                  </p>
                </div>
              ) : (
                <div className="text-xs text-text-faint">
                  Generate the coaching report to see your recommended next action.
                </div>
              )
            }
          >
            <div className="space-y-3">
              <div className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                Guidance for this call
              </div>
              {guidanceCards.length === 0 ? (
                <p className="text-xs text-text-faint">
                  No guidance was surfaced during this session.
                </p>
              ) : (
                <ul className="flex flex-col gap-2">
                  {guidanceCards.map((card) => (
                    <li
                      key={card.id}
                      className="rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-xs leading-snug"
                    >
                      <div className="flex items-start gap-2">
                        <span className="text-sm leading-none">{card.emoji}</span>
                        <span className="flex-1 text-text-primary">{card.text}</span>
                      </div>
                    </li>
                  ))}
                </ul>
              )}
              <Button
                size="sm"
                variant="outline"
                className="w-full"
                onClick={() => setIsGuidanceOpen(true)}
              >
                Ask Nugget
              </Button>
            </div>
          </Sidebar>
        </div>

        <GuidancePanel
          cards={guidanceCards}
          asks={asks}
          sessionId={activeSessionId}
          isOpen={isGuidanceOpen}
          onToggle={() => setIsGuidanceOpen((v) => !v)}
          onDismiss={handleDismissGuidance}
          onAsk={handleAsk}
          readOnly={true}
          hideTrigger={true}
        />
      </>
    );
  }

  // Loading state while getSession resolves.
  return (
    <div className="flex min-h-screen items-center justify-center bg-surface-0">
      <p className="text-sm text-text-faint">
        {error ? error : "Loading session..."}
      </p>
    </div>
  );
}
