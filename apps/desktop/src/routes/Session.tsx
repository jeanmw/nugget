import { useEffect, useMemo, useRef, useState, useCallback } from "react";
import { useNavigate, useParams, useSearchParams } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  askSession,
  dismissGuidanceCard,
  getAudit,
  getSession,
  startFileSession,
  stopFileSession,
  stopLiveSession,
  toggleMicMute,
  updateSessionTitle,
} from "@/lib/ipc";
import { Mic, MicOff } from "lucide-react";
import type {
  AgendaQuestion,
  Audit as AuditType,
  AskProvider,
  GuidanceCardRow,
  SessionAskRow,
  SessionDetail,
} from "@/lib/types";
import AgendaList from "@/components/AgendaList";
import AgendaPanel from "@/components/AgendaPanel";
import Button from "@/components/Button";
import CallSummarySection from "@/components/CallSummarySection";
import CollapsibleSection from "@/components/CollapsibleSection";
import ExportMenu from "@/components/ExportMenu";
import FollowupEmailSection from "@/components/FollowupEmailSection";
import GuidancePanel from "@/components/GuidancePanel";

const DEFAULT_SESSION_TITLE = "Untitled session";

/** localStorage key gating the first-call onboarding nudge. Presence of
 *  any value means "user has already seen it; don't show again." */
const DEMO_NUDGE_FLAG_KEY = "nugget.demoNudgeSeen";

/** Map persisted session data into TranscriptLine[] with the `nudged`
 *  flag derived from each nudge's `tAnchor`. Mirrors the live handler's
 *  anchor-matching logic (line whose [t_start, t_end] contains the
 *  anchor wins; else nearest by |t_end - anchor|) so review-entry
 *  preserves the inline highlights that flashed during the live call. */
function annotateNudgedLines(data: SessionDetail): TranscriptLine[] {
  const finals = data.utterances
    .map((u, i) => ({ i, u }))
    .filter((x) => x.u.isFinal);

  const nudgedIdx = new Set<number>();
  for (const n of data.nudges) {
    if (n.tAnchor <= 0) continue;
    // containing match
    let hit = finals.find(
      (x) => x.u.tStart <= n.tAnchor && n.tAnchor <= x.u.tEnd + 0.05,
    );
    if (!hit) {
      // nearest final by |t_end - t_anchor|
      let bestDelta = Infinity;
      for (const x of finals) {
        const d = Math.abs(x.u.tEnd - n.tAnchor);
        if (d < bestDelta) {
          bestDelta = d;
          hit = x;
        }
      }
    }
    if (hit) nudgedIdx.add(hit.i);
  }

  return data.utterances.map((u, i) => ({
    speaker: u.speaker,
    text: u.text,
    t_start: u.tStart,
    t_end: u.tEnd,
    is_final: u.isFinal,
    nudged: nudgedIdx.has(i),
  }));
}

interface UtteranceEvent {
  speaker: "founder" | "prospect" | "unknown";
  text: string;
  t_start: number;
  t_end: number;
  is_final: boolean;
}

interface NudgeEvent {
  emoji: string;
  text: string;
  severity: string;
  rule: string;
  evidence_quote: string;
  /** Transcript timestamp (seconds) the nudge is about. Used to anchor the
   *  highlight to the correct line even when API latency delays arrival. */
  t_anchor: number;
}

interface SpeakerStatsEvent {
  founder_ratio: number;
  total_seconds: number;
}

interface TranscriptLine {
  speaker: "founder" | "prospect" | "unknown";
  text: string;
  t_start: number;
  t_end: number;
  is_final: boolean;
  nudged: boolean;
}

interface ReviewNudge {
  emoji: string;
  text: string;
  severity: string;
  rule: string;
  evidenceQuote: string;
  tAnchor: number;
}

/** Compact nudge card shown in the right gutter next to the transcript
 *  line it anchors to. Drops the evidence quote — the adjacent line IS
 *  the evidence — and the rule label, which the bottom summary already
 *  surfaces. Color-coded by severity. */
function NudgeMarginCard({ nudge }: { nudge: ReviewNudge }): JSX.Element {
  const isSuggestion =
    nudge.severity === "suggestion" || nudge.severity === "info";
  return (
    <div
      className={`rounded-md border px-2.5 py-1.5 text-xs leading-snug ${
        isSuggestion
          ? "border-accent/25 bg-accent/5"
          : "border-signal-warn/25 bg-signal-warn/5"
      }`}
    >
      <div className="flex items-start gap-1.5">
        <span className="text-sm leading-none">{nudge.emoji}</span>
        <span
          className={`flex-1 font-medium ${
            isSuggestion ? "text-accent" : "text-signal-warn"
          }`}
        >
          {nudge.text}
        </span>
      </div>
    </div>
  );
}

/** Onboarding demo nudge shown in the right gutter at call start, so the
 *  user knows where real coaching will appear. Visually echoes a real
 *  nudge (same shape, accent color) but with a dashed border and an
 *  explicit "Demo" tag so it can't be mistaken for actual coaching.
 *  Frontend-only — never persists, never counted in metrics. Currently
 *  shown on every live call for demo/dev iteration; will be gated to
 *  first-call-only once we settle on the UI.
 */
function DemoNudgeCard({ onDismiss }: { onDismiss: () => void }): JSX.Element {
  return (
    <div className="group relative rounded-md border border-dashed border-accent/50 bg-accent/5 px-2.5 py-1.5 text-xs leading-snug">
      <div className="flex items-start gap-1.5 pr-4">
        <span className="text-sm leading-none">👋</span>
        <div className="flex-1">
          <span className="mb-0.5 inline-block rounded bg-accent/20 px-1 py-px text-[9px] font-semibold uppercase tracking-wider text-accent">
            Demo
          </span>
          <p className="font-medium text-accent">
            Live coaching nudges will appear here as you talk.
          </p>
        </div>
      </div>
      <button
        type="button"
        onClick={onDismiss}
        aria-label="Dismiss demo nudge"
        className="absolute right-1 top-1 flex h-4 w-4 items-center justify-center rounded text-text-faint opacity-60 transition-opacity hover:bg-accent/15 hover:opacity-100"
      >
        <svg width="10" height="10" viewBox="0 0 16 16" fill="none" aria-hidden="true">
          <path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
        </svg>
      </button>
    </div>
  );
}

/** Guidance card shown in the right gutter alongside nudges. Content
 *  is the literal question the founder should ask next, so render it
 *  in italic with an "Ask →" prefix to signal "say this out loud".
 *  Outline-only (no bg fill) to visually distinguish from the filled
 *  nudge cards when they stack in the same gutter. */
function GuidanceMarginCard({
  card,
}: {
  card: GuidanceCardRow;
}): JSX.Element {
  return (
    <div className="rounded-md border border-text-muted/30 bg-transparent px-2.5 py-1.5 text-xs leading-snug">
      <div className="flex items-start gap-1.5">
        <span className="text-sm leading-none">{card.emoji}</span>
        <span className="flex-1 italic text-text-primary">{card.text}</span>
      </div>
    </div>
  );
}

interface GuidanceCardEvent {
  id: number;
  kind: "follow_up" | "might_be_missing" | "verify";
  emoji: string;
  text: string;
  evidenceQuote: string;
  tAnchor: number;
  createdAt: string;
}

export default function Session(): JSX.Element {
  const navigate = useNavigate();
  const { id } = useParams<{ id: string }>();
  const [searchParams] = useSearchParams();
  const filePath = searchParams.get("file");
  const liveSid = searchParams.get("sid");
  const isLive = Boolean(liveSid);

  // Review mode: navigated to /session/:id with no query params
  const isReview = !filePath && !isLive;

  const [lines, setLines] = useState<TranscriptLine[]>([]);
  const [activeNudge, setActiveNudge] = useState<NudgeEvent | null>(null);
  /** Transcript-time seconds between the nudge's anchor and the latest
   *  utterance at the moment the nudge arrived. Shown as "Ns ago" when
   *  the nudge is stale enough to feel disconnected from the current
   *  conversational beat (>6s). */
  const [activeNudgeLagSec, setActiveNudgeLagSec] = useState<number>(0);
  const [reviewNudges, setReviewNudges] = useState<ReviewNudge[]>([]);
  const [stats, setStats] = useState<SpeakerStatsEvent | null>(null);
  const [elapsed, setElapsed] = useState(0);
  const [currentInterim, setCurrentInterim] = useState<UtteranceEvent | null>(null);
  const [sessionComplete, setSessionComplete] = useState(false);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [micMuted, setMicMuted] = useState(false);
  // For live sessions, we verify the session is still actively recording before
  // showing the recording UI. Prevents back-navigation from /audit/:id rendering
  // the recording branch for an already-complete session (the history URL still
  // carries ?sid= even though recording has stopped).
  const [liveSessionVerified, setLiveSessionVerified] = useState(!isLive);
  const [error, setError] = useState<string | null>(null);
  const [reviewData, setReviewData] = useState<SessionDetail | null>(null);

  const [title, setTitle] = useState<string>(DEFAULT_SESSION_TITLE);
  const [isEditingTitle, setIsEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState<string>(DEFAULT_SESSION_TITLE);
  const titleInputRef = useRef<HTMLInputElement>(null);

  const [guidanceCards, setGuidanceCards] = useState<GuidanceCardRow[]>([]);
  const [asks, setAsks] = useState<SessionAskRow[]>([]);
  /** Gates the audit-only options in the ExportMenu. */
  const [hasAudit, setHasAudit] = useState(false);
  /** The loaded audit — drives the CallSummarySection on the review page. */
  const [audit, setAudit] = useState<AuditType | null>(null);
  /** True while audit generation is in progress (immediately after Stop). */
  const [summaryLoading, setSummaryLoading] = useState(false);
  /** Set when session:audit_skipped fires — no transcript to summarize. */
  const [summarySkipped, setSummarySkipped] = useState(false);
  /** Set when session:audit_failed fires — surface error + retry in UI. */
  const [auditError, setAuditError] = useState<string | null>(null);
  /** Controlled open state for the Transcript collapsible (so nudge-jump can expand it). */
  const [transcriptOpen, setTranscriptOpen] = useState(false);

  /** Transcript-line index currently highlighted because the user clicked
   *  a nudge in review. Cleared by a timeout so the pulse is brief. */
  const [highlightedLineIdx, setHighlightedLineIdx] = useState<number | null>(
    null,
  );
  const highlightTimeoutRef = useRef<ReturnType<typeof setTimeout>>();
  // Panel starts closed on live/file; in review we keep it closed by default
  // too — the count badge on the tab signals "there's stuff in here".
  const [isGuidanceOpen, setIsGuidanceOpen] = useState(false);

  const [agendaQuestions, setAgendaQuestions] = useState<AgendaQuestion[]>([]);

  // First-call-only onboarding hint. Initialized from localStorage so it
  // sticks across navigations within an install. Cleared by removing the
  // `nugget.demoNudgeSeen` key in DevTools → Application → Local Storage
  // (or `localStorage.removeItem("nugget.demoNudgeSeen")` in the Console).
  const [showDemoNudge, setShowDemoNudge] = useState(() => {
    try {
      return window.localStorage.getItem(DEMO_NUDGE_FLAG_KEY) === null;
    } catch {
      return false;
    }
  });

  const scrollRef = useRef<HTMLDivElement>(null);
  // "Stick to bottom" flag: stays true while the user is scrolled near the
  // bottom, so new transcript lines auto-scroll; flips false if they scroll up
  // to read earlier context so we don't yank them back down.
  const stickToBottomRef = useRef(true);
  const timerRef = useRef<ReturnType<typeof setInterval>>();
  const nudgeTimeoutRef = useRef<ReturnType<typeof setTimeout>>();

  // Review mode: load session data from SQLite
  useEffect(() => {
    if (!isReview || !id) return;
    console.log("[Session effect:reviewLoad] triggered", { id, isReview });

    // Review routes don't carry `?sid=` in the URL, but we still need
    // the session id for mutations like renaming the title, so mirror
    // the route param into sessionId.
    setSessionId(id);

    getSession(id)
      .then((data) => {
        console.log("[Session effect:reviewLoad] getSession resolved", { id, status: data.status, utteranceCount: data.utterances.length });
        setReviewData(data);
        setTitle(data.title || DEFAULT_SESSION_TITLE);
        setLines(annotateNudgedLines(data));
        setReviewNudges(
          data.nudges.map((n) => ({
            emoji: n.emoji,
            text: n.text,
            severity: n.severity,
            rule: n.rule,
            evidenceQuote: n.evidenceQuote,
            tAnchor: n.tAnchor,
          })),
        );
        setGuidanceCards(data.guidance ?? []);
        setAsks(data.asks ?? []);
        setElapsed(data.durationSec);
        setSessionComplete(true);
      })
      .catch((e) => {
        setError(String(e));
      });

    // Try to load existing audit (silent if not yet generated)
    getAudit(id)
      .then((data) => {
        setAudit(data);
        setHasAudit(true);
      })
      .catch(() => {
        setHasAudit(false);
      });
  }, [isReview, id]);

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

  // Start the file session on mount (live sessions are already started by Home)
  useEffect(() => {
    if (isReview) return;
    if (isLive) {
      setSessionId(liveSid);
      return;
    }

    if (!filePath) return;

    let cancelled = false;

    startFileSession(filePath)
      .then((sid) => {
        if (!cancelled) setSessionId(sid);
      })
      .catch((e) => {
        if (!cancelled) setError(String(e));
      });

    return () => {
      cancelled = true;
    };
  }, [filePath, isLive, liveSid, isReview]);

  // Elapsed timer
  useEffect(() => {
    if (sessionComplete || isReview) return;
    timerRef.current = setInterval(() => {
      setElapsed((prev) => prev + 1);
    }, 1000);
    return () => clearInterval(timerRef.current);
  }, [sessionComplete, isReview]);

  // Mark the demo nudge as seen the moment we enter live mode with it
  // showing — that way even if the user kills the app before dismissing,
  // their *next* call won't re-show it. Idempotent.
  useEffect(() => {
    if (isReview) return;
    if (!showDemoNudge) return;
    try {
      window.localStorage.setItem(DEMO_NUDGE_FLAG_KEY, String(Date.now()));
    } catch {
      /* localStorage unavailable — fall through, nudge will re-show next launch */
    }
  }, [isReview, showDemoNudge]);

  // Listen for Tauri events (only in live/file mode)
  useEffect(() => {
    if (isReview) return;

    const unlisteners: UnlistenFn[] = [];

    listen<UtteranceEvent>("transcript:utterance", (event) => {
      const u = event.payload;
      if (u.is_final && u.text.trim()) {
        setLines((prev) => {
          if (prev.length > 0) {
            const last = prev[prev.length - 1]!;
            const lastText = last.text.trim();
            const newText = u.text.trim();
            if (lastText === newText) return prev;
            if (lastText.includes(newText)) return prev;
            if (newText.includes(lastText)) {
              const updated = [...prev];
              updated[updated.length - 1] = { ...u, nudged: last.nudged };
              return updated;
            }
          }
          return [...prev, { ...u, nudged: false }];
        });
        setCurrentInterim(null);
      } else if (!u.is_final) {
        setCurrentInterim(u);
      }
    }).then((u) => unlisteners.push(u));

    listen<NudgeEvent>("coach:nudge", (event) => {
      const nudge = event.payload;
      setActiveNudge(nudge);
      setReviewNudges((prev) => [
        ...prev,
        {
          emoji: nudge.emoji,
          text: nudge.text,
          severity: nudge.severity,
          rule: nudge.rule,
          evidenceQuote: nudge.evidence_quote,
          tAnchor: nudge.t_anchor,
        },
      ]);

      setLines((prev) => {
        if (prev.length === 0) {
          setActiveNudgeLagSec(0);
          return prev;
        }
        const updated = [...prev];

        // Anchor by transcript timestamp (t_anchor). Prefer the line whose
        // [t_start, t_end] contains the anchor; fall back to the nearest
        // final line by |t_end - t_anchor|. Only if t_anchor is missing
        // (legacy nudges) do we fall back to evidence-quote substring match.
        let bestIdx = updated.length - 1;
        if (nudge.t_anchor > 0) {
          const containing = updated.findIndex(
            (l) =>
              l.is_final &&
              l.t_start <= nudge.t_anchor &&
              nudge.t_anchor <= l.t_end + 0.05,
          );
          if (containing >= 0) {
            bestIdx = containing;
          } else {
            let bestDelta = Infinity;
            updated.forEach((l, i) => {
              if (!l.is_final) return;
              const d = Math.abs(l.t_end - nudge.t_anchor);
              if (d < bestDelta) {
                bestDelta = d;
                bestIdx = i;
              }
            });
          }
        } else {
          const quote = nudge.evidence_quote?.toLowerCase() ?? "";
          if (quote) {
            for (
              let i = updated.length - 1;
              i >= Math.max(0, updated.length - 15);
              i--
            ) {
              if (updated[i]!.text.toLowerCase().includes(quote.slice(0, 30))) {
                bestIdx = i;
                break;
              }
            }
          }
        }

        // "N s ago" badge driver: how far behind the conversation is the
        // thing this nudge is about, measured in transcript seconds (not
        // wall clock — user cares about what's on screen).
        const latestT = updated[updated.length - 1]!.t_end;
        const anchor = nudge.t_anchor > 0 ? nudge.t_anchor : updated[bestIdx]!.t_end;
        setActiveNudgeLagSec(Math.max(0, latestT - anchor));

        updated[bestIdx] = { ...updated[bestIdx]!, nudged: true };
        return updated;
      });

      if (nudgeTimeoutRef.current) clearTimeout(nudgeTimeoutRef.current);
      nudgeTimeoutRef.current = setTimeout(() => setActiveNudge(null), 10000);
    }).then((u) => unlisteners.push(u));

    listen<SpeakerStatsEvent>("transcript:speaker_stats", (event) => {
      setStats(event.payload);
    }).then((u) => unlisteners.push(u));

    listen<GuidanceCardEvent>("coach:guidance", (event) => {
      const c = event.payload;
      setGuidanceCards((prev) => [
        ...prev,
        {
          id: c.id,
          kind: c.kind,
          emoji: c.emoji,
          text: c.text,
          evidenceQuote: c.evidenceQuote,
          tAnchor: c.tAnchor,
          createdAt: c.createdAt,
          dismissed: false,
        },
      ]);
    }).then((u) => unlisteners.push(u));

    listen<string>("session:complete", (event) => {
      console.log("[Session event:session:complete]", { payload: event.payload, sessionId });
      setSessionComplete(true);
      clearInterval(timerRef.current);
      // Hydrate the post-session review layout in-place so the user doesn't
      // have to navigate away. summaryLoading was set on Stop click; it stays
      // true until session:audit_ready fires.
      const sid = event.payload || sessionId;
      if (!sid) return;
      getSession(sid)
        .then((data) => {
          console.log("[Session event:session:complete] getSession resolved", { sid, status: data.status, utteranceCount: data.utterances.length });
          setReviewData(data);
          setReviewNudges(
            data.nudges.map((n) => ({
              emoji: n.emoji,
              text: n.text,
              severity: n.severity,
              rule: n.rule,
              evidenceQuote: n.evidenceQuote,
              tAnchor: n.tAnchor,
            })),
          );
          setGuidanceCards(data.guidance ?? []);
          setAsks(data.asks ?? []);
        })
        .catch(() => {
          // Non-fatal — the live state is already on screen.
        });
      // Audit may already be done (fast calls); if not, session:audit_ready will fire.
      getAudit(sid)
        .then((data) => {
          setAudit(data);
          setHasAudit(true);
          setSummaryLoading(false);
        })
        .catch(() => {
          /* audit not ready yet; session:audit_ready listener will pick it up */
        });
    }).then((u) => unlisteners.push(u));

    return () => {
      unlisteners.forEach((u) => u());
      if (nudgeTimeoutRef.current) clearTimeout(nudgeTimeoutRef.current);
      if (highlightTimeoutRef.current) clearTimeout(highlightTimeoutRef.current);
    };
  }, [isReview]);

  // Load the persisted title + agenda for live/file sessions once we have an id
  // (review mode hydrates both from getSession above).
  useEffect(() => {
    console.log("[Session effect:liveTitleLoad] triggered", { sessionId, isReview });
    if (isReview || !sessionId) return;
    let cancelled = false;
    getSession(sessionId)
      .then((data) => {
        if (cancelled) return;
        if (data.title) setTitle(data.title);
        if (data.callPlan.length > 0) {
          setAgendaQuestions(
            data.callPlan.map((text, i) => ({
              id: crypto.randomUUID(),
              text,
              covered: data.callPlanCovered[i] ?? false,
            })),
          );
        }
        // If the session is already complete (e.g. back-navigation from /audit/:id
        // via a history URL that still carries ?sid=), switch to review mode.
        if (data.status === "complete") {
          setReviewData(data);
          setSessionComplete(true);
          setLines(annotateNudgedLines(data));
          setReviewNudges(
            data.nudges.map((n) => ({
              emoji: n.emoji,
              text: n.text,
              severity: n.severity,
              rule: n.rule,
              evidenceQuote: n.evidenceQuote,
              tAnchor: n.tAnchor,
            })),
          );
          setGuidanceCards(data.guidance ?? []);
          setAsks(data.asks ?? []);
          setElapsed(data.durationSec);
        }
        setLiveSessionVerified(true);
      })
      .catch(() => {
        // Non-fatal: show recording UI anyway.
        setLiveSessionVerified(true);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, isReview]);

  // Auto-scroll to the bottom when new content arrives, but only while the
  // user is already near the bottom. Direct scrollTop assignment is more
  // reliable than { behavior: "smooth" } for a fast-moving live transcript —
  // smooth animations get preempted by subsequent content and fall behind.
  useEffect(() => {
    if (!scrollRef.current || isReview) return;
    if (stickToBottomRef.current) {
      const el = scrollRef.current;
      el.scrollTop = el.scrollHeight;
    }
  }, [lines, currentInterim, isReview]);

  const handleScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    stickToBottomRef.current = distanceFromBottom < 80;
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

  /** Display-side merged transcript: consecutive finalized utterances
   *  from the same speaker collapse into one bubble so a single continuous
   *  sentence doesn't get chopped into 4–5 separate cards. Raw `lines`
   *  stays granular for coach windowing, nudge anchoring, and DB writes —
   *  the merge is purely a rendering concern. A merged bubble carries the
   *  earliest t_start, the latest t_end, OR-joined nudged flag, and the
   *  concatenated text. A small inter-utterance gap cap prevents merging
   *  across long pauses (where the speaker picked up an unrelated thread). */
  const mergedLines = useMemo<TranscriptLine[]>(() => {
    const GAP_MERGE_LIMIT_SEC = 4.0;
    const out: TranscriptLine[] = [];
    for (const l of lines) {
      const prev = out[out.length - 1];
      if (
        prev &&
        prev.is_final &&
        l.is_final &&
        prev.speaker === l.speaker &&
        l.t_start - prev.t_end <= GAP_MERGE_LIMIT_SEC
      ) {
        const joined = `${prev.text.trim()} ${l.text.trim()}`.replace(/\s+/g, " ");
        out[out.length - 1] = {
          ...prev,
          text: joined,
          t_end: l.t_end,
          nudged: prev.nudged || l.nudged,
        };
      } else {
        out.push({ ...l });
      }
    }
    return out;
  }, [lines]);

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

  /** Jump to a transcript line from the Nudge History. Expands the
   *  Transcript section if collapsed so the target line is visible. */
  const handleNudgeJump = useCallback(
    (nudge: ReviewNudge) => {
      const idx = findLineForNudge(nudge.tAnchor, nudge.evidenceQuote);
      setTranscriptOpen(true);
      // Wait for the expand animation before scrolling.
      setTimeout(() => scrollToLine(idx), 250);
    },
    [findLineForNudge, scrollToLine],
  );

  const handleAsk = useCallback(
    async (question: string, provider: AskProvider, model: string) => {
      if (!sessionId) throw new Error("no active session");
      const row = await askSession({
        sessionId,
        question,
        provider,
        model,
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

  const handleStop = useCallback(() => {
    if (sessionId) {
      if (isLive) {
        stopLiveSession(sessionId).catch(() => {});
      } else {
        stopFileSession(sessionId).catch(() => {});
      }
    }
    setSessionComplete(true);
    setSummaryLoading(true);
    clearInterval(timerRef.current);
  }, [sessionId, isLive]);

  const handleToggleMute = useCallback(async () => {
    if (!sessionId) return;
    try {
      const newState = await toggleMicMute(sessionId);
      setMicMuted(newState);
    } catch (e) {
      console.error("failed to toggle mic mute", e);
    }
  }, [sessionId]);

  const minutes = Math.floor(elapsed / 60);
  const seconds = elapsed % 60;

  // Task 3 diagnosis: log component render state on every render so we can
  // capture the exact sequence during the back-from-Coaching-Report repro.
  const renderBranch = reviewData !== null ? "review" : sessionComplete ? "post-stop-loading" : "recording";
  console.log("[Session render]", {
    sessionId: id ?? liveSid ?? "(none)",
    sessionStatus: sessionComplete ? "complete" : "recording",
    hasReviewData: Boolean(reviewData),
    isRecording: !sessionComplete && !isReview,
    branch: renderBranch,
  });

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

  // Review mode initial load
  if (isReview && !reviewData && !error) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-surface-0">
        <p className="text-sm text-text-faint">Loading session...</p>
      </div>
    );
  }

  // ── Transcript lines shared renderer (used inside CollapsibleSection) ──
  const transcriptContent = (
    <div className="space-y-3">
      {mergedLines.length === 0 && (
        <div className="py-8 text-center text-sm text-text-faint">
          No transcript data for this session.
        </div>
      )}
      {mergedLines.map((line, i) => {
        const lineNudges = nudgesByLineIdx.get(i) ?? [];
        const lineGuidance = guidanceByLineIdx.get(i) ?? [];
        const hasGutter = lineNudges.length > 0 || lineGuidance.length > 0;
        return (
          <div
            key={i}
            id={`transcript-line-${i}`}
            className="grid gap-2 lg:grid-cols-[minmax(0,1fr)_15rem] lg:gap-5"
          >
            <div
              className={`flex gap-3 rounded-lg px-3 py-2 transition-all duration-300 ${
                highlightedLineIdx === i
                  ? "bg-accent/25 ring-2 ring-accent shadow-[0_0_0_6px_rgba(230,242,104,0.18)]"
                  : line.nudged
                    ? "border-l-2 border-signal-warn bg-signal-warn/10"
                    : ""
              }`}
            >
              <div
                className={`mt-1 h-6 w-6 flex-shrink-0 rounded-full text-center text-[10px] font-bold leading-6 ${
                  line.speaker === "founder"
                    ? "bg-accent/20 text-accent"
                    : line.speaker === "prospect"
                      ? "bg-surface-2 text-text-faint"
                      : "bg-surface-1 text-text-faint"
                }`}
              >
                {line.speaker === "founder" ? "Y" : line.speaker === "prospect" ? "T" : "?"}
              </div>
              <div>
                <div className="text-[10px] uppercase tracking-widest text-text-faint">
                  {line.speaker === "founder" ? "You" : line.speaker === "prospect" ? "Them" : "Unknown"}
                </div>
                <p
                  className={`mt-0.5 text-sm leading-relaxed ${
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
              </aside>
            )}
          </div>
        );
      })}
    </div>
  );

  // Active session id for components — live session or review route param
  const activeSessionId = sessionId ?? id ?? "";

  // ── Review layout (shown when reviewData is populated) ──────────────
  if (reviewData !== null) {
    const finalCount = mergedLines.filter((l) => l.is_final).length;

    return (
      <div className="flex h-screen flex-col bg-surface-0">
        <header className="sticky top-0 z-10 flex items-center justify-between gap-4 border-b border-border-subtle bg-surface-0/80 px-8 py-3 backdrop-blur">
          <div className="flex min-w-0 flex-1 items-center gap-3">
            <span className="relative flex h-2.5 w-2.5 flex-shrink-0">
              <span className="relative inline-flex h-2.5 w-2.5 rounded-full bg-text-faint" />
            </span>
            <span className="flex-shrink-0 text-xs font-medium text-text-primary">
              Review
            </span>
            <span className="flex-shrink-0 font-mono text-xs text-text-faint">
              {String(minutes).padStart(2, "0")}:{String(seconds).padStart(2, "0")}
            </span>
            {isEditingTitle ? (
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
                className="min-w-0 flex-1 truncate rounded bg-surface-1 px-2 py-1 text-sm font-medium text-text-primary outline-none ring-1 ring-accent/40 focus:ring-accent"
                aria-label="Session title"
              />
            ) : (
              <button
                type="button"
                onClick={beginEditTitle}
                title="Click to rename"
                className="min-w-0 flex-1 truncate rounded px-2 py-1 text-left text-sm font-medium text-text-primary transition-colors hover:bg-surface-1"
              >
                {title}
              </button>
            )}
          </div>
          <div className="flex flex-shrink-0 items-center gap-3">
            <ExportMenu
              sessionId={activeSessionId}
              sessionTitle={title}
              hasAudit={hasAudit}
              variant="ghost"
            />
            <Button
              size="sm"
              variant="secondary"
              onClick={() => navigate(`/audit/${activeSessionId}`)}
            >
              View coaching report
            </Button>
            <Button size="sm" variant="ghost" onClick={() => navigate("/")}>
              Back to home
            </Button>
          </div>
        </header>

        <div
          ref={scrollRef}
          onScroll={handleScroll}
          className="min-h-0 flex-1 overflow-y-auto px-8 py-8"
        >
          <div className="mx-auto max-w-3xl">
            {/* 1. Call Summary — expanded */}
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

            {/* 2. Email draft — expanded */}
            <div className="mt-10">
              <FollowupEmailSection
                sessionId={activeSessionId}
                nextSteps={audit?.callSummary?.nextSteps}
              />
            </div>

            {/* 3. Agenda — collapsed */}
            {reviewData.callPlan.length > 0 && (
              <div className="mt-4">
                <CollapsibleSection
                  title="Agenda"
                  preview={`${reviewData.callPlan.length} questions`}
                >
                  <AgendaList questions={reviewData.callPlan} />
                </CollapsibleSection>
              </div>
            )}

            {/* 4. Transcript — collapsed, controlled so nudge-jump can expand it */}
            <div className="mt-4">
              <CollapsibleSection
                title="Transcript"
                preview={`${finalCount} utterances`}
                isOpen={transcriptOpen}
                onToggle={() => setTranscriptOpen((v) => !v)}
              >
                {transcriptContent}
              </CollapsibleSection>
            </div>

            {/* 5. Nudge History — collapsed */}
            {reviewNudges.length > 0 && (
              <div className="mt-4 mb-16">
                <CollapsibleSection
                  title="Nudge History"
                  preview={`${reviewNudges.length} nudges`}
                >
                  <div className="space-y-3">
                    {reviewNudges.map((nudge, i) => (
                      <button
                        key={i}
                        type="button"
                        onClick={() => handleNudgeJump(nudge)}
                        className={`flex w-full items-start gap-3 rounded-xl border px-5 py-4 text-left transition-colors ${
                          nudge.severity === "suggestion" || nudge.severity === "info"
                            ? "border-accent/20 bg-accent/5 hover:bg-accent/10"
                            : "border-signal-warn/20 bg-signal-warn/5 hover:bg-signal-warn/10"
                        }`}
                        title="Jump to the moment in the transcript"
                      >
                        <span className="text-2xl leading-none">{nudge.emoji}</span>
                        <div className="flex-1">
                          <div
                            className={`text-sm font-medium ${
                              nudge.severity === "suggestion" || nudge.severity === "info"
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
                          <p className="mt-1 text-[10px] text-text-faint">{nudge.rule}</p>
                        </div>
                      </button>
                    ))}
                  </div>
                </CollapsibleSection>
              </div>
            )}
          </div>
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
        />
      </div>
    );
  }

  // For live sessions, hold on a loading state until getSession confirms the
  // mode. This prevents the recording UI from flashing for sessions that are
  // already complete (e.g. back-navigation from /audit/:id with ?sid= in URL).
  if (!isReview && !liveSessionVerified) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-surface-0">
        <p className="text-sm text-text-faint">Loading session...</p>
      </div>
    );
  }

  // ── Live / file recording layout ────────────────────────────────────
  return (
    <div className="flex h-screen flex-col bg-surface-0">
      <header className="sticky top-0 z-10 flex items-center justify-between gap-4 border-b border-border-subtle bg-surface-0/80 px-8 py-3 backdrop-blur">
        <div className="flex min-w-0 flex-1 items-center gap-3">
          {!sessionComplete ? (
            <span className="relative flex h-2.5 w-2.5 flex-shrink-0">
              <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-red-400 opacity-75" />
              <span className="relative inline-flex h-2.5 w-2.5 rounded-full bg-red-500" />
            </span>
          ) : (
            <span className="relative flex h-2.5 w-2.5 flex-shrink-0">
              <span className="relative inline-flex h-2.5 w-2.5 rounded-full bg-green-500" />
            </span>
          )}
          <span className="flex-shrink-0 text-xs font-medium text-text-primary">
            {sessionComplete ? "Complete" : "Transcribing"}
          </span>
          <span className="flex-shrink-0 font-mono text-xs text-text-faint">
            {String(minutes).padStart(2, "0")}:{String(seconds).padStart(2, "0")}
          </span>
          {isEditingTitle ? (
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
              className="min-w-0 flex-1 truncate rounded bg-surface-1 px-2 py-1 text-sm font-medium text-text-primary outline-none ring-1 ring-accent/40 focus:ring-accent"
              aria-label="Session title"
            />
          ) : (
            <button
              type="button"
              onClick={beginEditTitle}
              title="Click to rename"
              className="min-w-0 flex-1 truncate rounded px-2 py-1 text-left text-sm font-medium text-text-primary transition-colors hover:bg-surface-1"
            >
              {title}
            </button>
          )}
        </div>
        <div className="flex flex-shrink-0 items-center gap-3">
          {stats && (
            <span className="text-xs text-text-faint">
              You: {Math.round(stats.founder_ratio * 100)}%
            </span>
          )}
          <span className="text-xs text-text-faint">{lines.filter((l) => l.is_final).length} utterances</span>
          {!sessionComplete && isLive && (
            <button
              type="button"
              onClick={handleToggleMute}
              title={micMuted ? "Unmute mic (you are off-record)" : "Mute mic (go off-record)"}
              className={`inline-flex h-7 w-7 items-center justify-center rounded-md transition-colors ${
                micMuted
                  ? "bg-signal-critical/15 text-signal-critical hover:bg-signal-critical/25"
                  : "text-text-muted hover:bg-surface-1 hover:text-text-primary"
              }`}
            >
              {micMuted ? <MicOff size={16} /> : <Mic size={16} />}
            </button>
          )}
          {!sessionComplete ? (
            <Button size="sm" variant="danger" onClick={handleStop}>
              Stop session
            </Button>
          ) : (
            <Button size="sm" variant="secondary" onClick={() => navigate("/")}>
              Done
            </Button>
          )}
        </div>
      </header>

      {/* Live agenda panel — only visible while recording is active */}
      {isLive && !sessionComplete && (
        <AgendaPanel
          questions={agendaQuestions}
          sessionId={sessionId}
          onQuestionsChange={setAgendaQuestions}
        />
      )}

      <div
        ref={scrollRef}
        onScroll={handleScroll}
        className="min-h-0 flex-1 overflow-y-auto px-8 py-6"
      >
        <div className="mx-auto max-w-4xl space-y-4">
          {lines.length === 0 && !sessionComplete && (
            <motion.div
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              className="py-20 text-center text-sm text-text-faint"
            >
              Connecting to Deepgram... transcript will appear as audio streams.
            </motion.div>
          )}
          {showDemoNudge && !sessionComplete && (
            <motion.div
              initial={{ opacity: 0, x: 8 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0 }}
              transition={{ delay: 1.5, duration: 0.4 }}
              className="grid gap-2 lg:grid-cols-[minmax(0,1fr)_15rem] lg:gap-5"
            >
              <div className="hidden items-center justify-end px-3 text-xs italic text-text-faint lg:flex">
                <span aria-hidden="true">Coaching appears here →</span>
              </div>
              <aside className="lg:pt-1">
                <DemoNudgeCard onDismiss={() => setShowDemoNudge(false)} />
              </aside>
            </motion.div>
          )}
          {mergedLines.map((line, i) => {
            const lineNudges = nudgesByLineIdx.get(i) ?? [];
            const lineGuidance = guidanceByLineIdx.get(i) ?? [];
            const hasGutter = lineNudges.length > 0 || lineGuidance.length > 0;
            return (
              <div
                key={i}
                id={`transcript-line-${i}`}
                className="grid gap-2 lg:grid-cols-[minmax(0,1fr)_15rem] lg:gap-5"
              >
                <motion.div
                  initial={{ opacity: 0, y: 6 }}
                  animate={{ opacity: 1, y: 0 }}
                  transition={{ duration: 0.25 }}
                  className={`flex gap-3 rounded-lg px-3 py-2 transition-all duration-300 ${
                    line.nudged
                      ? "border-l-2 border-signal-warn bg-signal-warn/10"
                      : ""
                  }`}
                >
                  <div
                    className={`mt-1 h-6 w-6 flex-shrink-0 rounded-full text-center text-[10px] font-bold leading-6 ${
                      line.speaker === "founder"
                        ? "bg-accent/20 text-accent"
                        : line.speaker === "prospect"
                          ? "bg-surface-2 text-text-faint"
                          : "bg-surface-1 text-text-faint"
                    }`}
                  >
                    {line.speaker === "founder" ? "Y" : line.speaker === "prospect" ? "T" : "?"}
                  </div>
                  <div>
                    <div className="text-[10px] uppercase tracking-widest text-text-faint">
                      {line.speaker === "founder" ? "You" : line.speaker === "prospect" ? "Them" : "Unknown"}
                    </div>
                    <p
                      className={`mt-0.5 text-sm leading-relaxed ${
                        line.is_final ? "text-text-primary" : "text-text-muted italic"
                      }`}
                    >
                      {line.text}
                    </p>
                  </div>
                </motion.div>
                {hasGutter && (
                  <aside className="space-y-1.5 lg:pt-1">
                    {lineNudges.map((nudge, k) => (
                      <NudgeMarginCard key={`n${k}`} nudge={nudge} />
                    ))}
                    {lineGuidance.map((card) => (
                      <GuidanceMarginCard key={`g${card.id}`} card={card} />
                    ))}
                  </aside>
                )}
              </div>
            );
          })}
          {currentInterim && !sessionComplete && (
            <div className="flex gap-3 opacity-50">
              <div className="mt-1 h-6 w-6 flex-shrink-0 rounded-full bg-surface-1 text-center text-[10px] font-bold leading-6 text-text-faint">
                {currentInterim.speaker === "founder" ? "Y" : "T"}
              </div>
              <p className="mt-1 text-sm italic leading-relaxed text-text-muted">
                {currentInterim.text}
              </p>
            </div>
          )}
          {sessionComplete && lines.length > 0 && (
            <motion.div
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              className="py-8 text-center text-sm text-text-faint"
            >
              Session complete.
            </motion.div>
          )}
        </div>
      </div>

      <AnimatePresence>
        {activeNudge && (
          <motion.div
            initial={{ opacity: 0, y: 20, scale: 0.95 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 10, scale: 0.95 }}
            transition={{ type: "spring", stiffness: 400, damping: 30 }}
            className={`fixed bottom-8 right-8 z-50 flex max-w-sm items-start gap-4 rounded-2xl border px-6 py-5 shadow-2xl shadow-black/40 ${
              activeNudge.severity === "suggestion"
                ? "border-accent/30 bg-surface-1"
                : "border-signal-warn/30 bg-surface-1"
            }`}
          >
            <span className="text-3xl leading-none">{activeNudge.emoji}</span>
            <div className="flex-1">
              <div className={`text-base font-semibold leading-snug ${
                activeNudge.severity === "suggestion" ? "text-accent" : "text-signal-warn"
              }`}>
                {activeNudge.text}
              </div>
              {activeNudge.evidence_quote && (
                <div className="mt-2 text-sm italic leading-relaxed text-text-muted">
                  &ldquo;{activeNudge.evidence_quote.slice(0, 120)}
                  {activeNudge.evidence_quote.length > 120 ? "..." : ""}&rdquo;
                </div>
              )}
              <div className="mt-2 flex items-center gap-2 text-xs text-text-faint">
                <span>
                  {activeNudge.severity === "suggestion"
                    ? "Nugget suggestion"
                    : "Nugget flag"}
                </span>
                {activeNudgeLagSec > 6 && (
                  <span
                    className="rounded-full bg-surface-2 px-2 py-0.5 text-[10px] font-medium text-text-muted"
                    title="This nudge is about earlier content in the call"
                  >
                    {Math.round(activeNudgeLagSec)}s ago
                  </span>
                )}
              </div>
            </div>
          </motion.div>
        )}
      </AnimatePresence>

      <GuidancePanel
        cards={guidanceCards}
        asks={asks}
        sessionId={sessionId}
        isOpen={isGuidanceOpen}
        onToggle={() => setIsGuidanceOpen((v) => !v)}
        onDismiss={handleDismissGuidance}
        onAsk={handleAsk}
        readOnly={false}
      />
    </div>
  );
}
