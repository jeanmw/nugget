import { useEffect, useMemo, useRef, useState, useCallback } from "react";
import { useNavigate, useParams, useSearchParams } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  askSession,
  dismissGuidanceCard,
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
  AskProvider,
  GuidanceCardRow,
  SessionAskRow,
} from "@/lib/types";
import AgendaPanel from "@/components/AgendaPanel";
import AutoStopBanner from "@/components/AutoStopBanner";
import Button from "@/components/Button";
import GuidancePanel from "@/components/GuidancePanel";
import { getSettings } from "@/lib/ipc";
import {
  DemoNudgeCard,
  GuidanceMarginCard,
  NudgeMarginCard,
} from "@/components/TranscriptCards";
import {
  annotateNudgedLines,
  type GuidanceCardEvent,
  type NudgeEvent,
  type ReviewNudge,
  type SpeakerStatsEvent,
  type TranscriptLine,
  type UtteranceEvent,
} from "@/lib/transcript";

const DEFAULT_SESSION_TITLE = "Untitled session";

/** localStorage key gating the first-call onboarding nudge. Presence of
 *  any value means "user has already seen it; don't show again." */
const DEMO_NUDGE_FLAG_KEY = "nugget.demoNudgeSeen";


export default function LiveSession(): JSX.Element {
  const navigate = useNavigate();
  useParams<{ id: string }>();
  const [searchParams, setSearchParams] = useSearchParams();
  const filePath = searchParams.get("file");
  const liveSid = searchParams.get("sid");
  const isLive = Boolean(liveSid);
  const isReview = false as const;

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

  const [title, setTitle] = useState<string>(DEFAULT_SESSION_TITLE);
  const [isEditingTitle, setIsEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState<string>(DEFAULT_SESSION_TITLE);
  const titleInputRef = useRef<HTMLInputElement>(null);

  const [guidanceCards, setGuidanceCards] = useState<GuidanceCardRow[]>([]);
  const [asks, setAsks] = useState<SessionAskRow[]>([]);
  const highlightTimeoutRef = useRef<ReturnType<typeof setTimeout>>();
  // Panel starts closed on live/file; in review we keep it closed by default
  // too — the count badge on the tab signals "there's stuff in here".
  const [isGuidanceOpen, setIsGuidanceOpen] = useState(false);

  const [agendaQuestions, setAgendaQuestions] = useState<AgendaQuestion[]>([]);

  // ── Auto-stop state ─────────────────────────────────────────────────
  /** True once the soft-stop countdown banner is showing. */
  const [autoStopArmed, setAutoStopArmed] = useState(false);
  /** Banner copy: "Meeting closed" / "Session at 4 hours" etc. */
  const [autoStopReason, setAutoStopReason] = useState("");
  /** Countdown duration for the current arm. Always 60s today; the
   *  banner reads its starting value from this prop on (re-)arm. */
  const [autoStopSeconds, setAutoStopSeconds] = useState(60);
  /** "zoom" | "teams" | "meet" — the meeting app whose detection
   *  anchored this session. Set when the first `meeting:detected` event
   *  arrives; subsequent meeting starts/ends from other apps are
   *  ignored (they're noise relative to the call we're recording). */
  const startedWithRef = useRef<"zoom" | "teams" | "meet" | null>(null);
  /** Wall-clock ms of the most recent transcript utterance. Powers the
   *  recent-speech guard: even if the meeting window is gone, suppress
   *  the auto-stop arm when speech arrived in the last 30s — almost
   *  always means the call is genuinely still happening and the
   *  detector tripped a false positive. */
  const lastUtteranceAtRef = useRef<number>(0);
  /** Settings toggle — when false, `meeting:ended` events are observed
   *  but never trigger the banner. Loaded once on mount. */
  const autoStopEnabledRef = useRef<boolean>(true);
  /** Has the user explicitly cancelled the auto-stop for this detected
   *  meeting cycle? If so, suppress re-arming until the detector
   *  observes a fresh meeting:detected → meeting:ended cycle. */
  const userCancelledAutoStopRef = useRef<boolean>(false);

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

  // (Review-only data loading + audit listeners now live in ReviewSession.)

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

  // Once the session is complete, tag the URL with `done=1` so AppShell
  // un-suppresses the global nav. We keep `sid=` / `file=` in place so the
  // SessionRouter still mounts LiveSession (its complete-state branch is
  // what's on screen).
  useEffect(() => {
    if (!sessionComplete) return;
    if (searchParams.get("done") === "1") return;
    const next = new URLSearchParams(searchParams);
    next.set("done", "1");
    setSearchParams(next, { replace: true });
  }, [sessionComplete, searchParams, setSearchParams]);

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
      // Touch the recent-speech timestamp on every utterance (interim
      // or final) — interim arrivals also imply someone is speaking
      // right now, which is exactly what the guard cares about.
      lastUtteranceAtRef.current = Date.now();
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
      // Audit display is the ReviewSession's job; live just stops here.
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

  // Load the auto-stop preference once on mount. Default to enabled if
  // the settings shape is missing the field (older settings.json).
  useEffect(() => {
    let cancelled = false;
    getSettings()
      .then((raw) => {
        if (cancelled) return;
        const md = (raw as { meeting_detection?: { auto_stop_on_end?: boolean } })
          .meeting_detection;
        autoStopEnabledRef.current =
          typeof md?.auto_stop_on_end === "boolean" ? md.auto_stop_on_end : true;
      })
      .catch(() => {
        autoStopEnabledRef.current = true;
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Anchor + arm/disarm logic for auto-stop. Reuses the meeting:detected
  // events the meeting_detector already emits (cold_start + live), and
  // listens for the new meeting:ended event to arm the soft-stop banner.
  // Also handles the 4h cap path via session:cap_reached.
  useEffect(() => {
    if (isReview) return;
    const unlisteners: UnlistenFn[] = [];

    interface MeetingDetectedPayload {
      app: "zoom" | "teams" | "meet";
    }
    interface MeetingEndedPayload {
      app: "zoom" | "teams" | "meet";
    }

    listen<MeetingDetectedPayload>("meeting:detected", (event) => {
      // First detected meeting in this session wins. Subsequent
      // meeting:detected events from other apps are noise.
      if (startedWithRef.current === null) {
        startedWithRef.current = event.payload.app;
      } else if (event.payload.app === startedWithRef.current) {
        // Same meeting reappeared after a transient absence — clear the
        // user-cancelled flag so a future end-event can re-arm.
        userCancelledAutoStopRef.current = false;
      }
    }).then((u) => unlisteners.push(u));

    listen<MeetingEndedPayload>("meeting:ended", (event) => {
      if (sessionComplete) return;
      if (!autoStopEnabledRef.current) return;
      // Only react to the meeting that anchored this session. Ignore
      // incidental Teams/Meet/Zoom ending elsewhere on the user's
      // machine while the real call is still going.
      if (
        startedWithRef.current === null ||
        event.payload.app !== startedWithRef.current
      ) {
        return;
      }
      if (userCancelledAutoStopRef.current) {
        return;
      }
      // Recent-speech guard: if Deepgram is still emitting utterances,
      // the call is still happening — the detector saw the window flap
      // and we should not auto-stop. The detector will re-fire after
      // its next absence threshold if the window stays gone.
      const RECENT_SPEECH_MS = 30_000;
      if (Date.now() - lastUtteranceAtRef.current < RECENT_SPEECH_MS) {
        console.log(
          "[auto-stop] meeting:ended deferred — recent transcript utterance",
        );
        return;
      }
      setAutoStopReason("Meeting closed");
      setAutoStopSeconds(60);
      setAutoStopArmed(true);
    }).then((u) => unlisteners.push(u));

    listen<{ hours: number }>("session:cap_reached", (event) => {
      if (sessionComplete) return;
      const hrs = event.payload?.hours ?? 4;
      setAutoStopReason(`Session has been running for ${hrs} hours`);
      setAutoStopSeconds(60);
      setAutoStopArmed(true);
    }).then((u) => unlisteners.push(u));

    return () => {
      unlisteners.forEach((u) => u());
    };
  }, [isReview, sessionComplete]);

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
            <Button
              size="sm"
              variant="primary"
              onClick={() => sessionId && navigate(`/session/${sessionId}`)}
            >
              See review
            </Button>
          )}
        </div>
      </header>

      <AutoStopBanner
        armed={autoStopArmed && !sessionComplete}
        reason={autoStopReason}
        totalSeconds={autoStopSeconds}
        onKeep={() => {
          setAutoStopArmed(false);
          userCancelledAutoStopRef.current = true;
        }}
        onStop={() => {
          setAutoStopArmed(false);
          handleStop();
        }}
      />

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
