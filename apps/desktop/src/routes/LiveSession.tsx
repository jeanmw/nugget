import { useEffect, useMemo, useRef, useState, useCallback } from "react";
import { useNavigate, useParams, useSearchParams } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import { emit, listen, type UnlistenFn } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import {
  askSession,
  copySessionExport,
  getCustomMode,
  getSession,
  recordReportSurfaceOpened,
  startFileSession,
  stopFileSession,
  startLiveSession,
  stopLiveSession,
  stopPracticeSession,
  switchSessionMode,
  toggleMicMute,
  updateSessionTitle,
  type EndReason,
} from "@/lib/ipc";
import { AlertTriangle, Mic, MicOff, Pause, PictureInPicture2, Play, Square } from "lucide-react";
import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from "@tauri-apps/plugin-notification";
import type {
  AgendaQuestion,
  BuiltinMode,
  GuidanceCardRow,
  SessionAskRow,
  SessionMode,
} from "@/lib/types";
import {
  DISCOVERY_MODE,
  sessionModeEquals,
  sessionModeFromWire,
} from "@/lib/types";
import AgendaPanel from "@/components/AgendaPanel";
import AutoStopBanner from "@/components/AutoStopBanner";
import Breadcrumb from "@/components/Breadcrumb";
import Button from "@/components/Button";
import AskBar from "@/components/AskBar";
import ModeConfirmBanner from "@/components/ModeConfirmBanner";
import ModePickerModal from "@/components/ModePickerModal";
import PageHeader from "@/components/PageHeader";
import {
  closeCoachingOverlay,
  getSettings,
  openCoachingOverlay,
  openScreenRecordingSettings,
  openMicrophoneSettings,
  screenRecordingPermitted,
  setCoachingOverlayVisible,
  setSessionPaused,
} from "@/lib/ipc";
import {
  DemoNudgeCard,
  GuidanceMarginCard,
  LiveGuidanceCard,
  LiveNudgeCard,
  NudgeMarginCard,
} from "@/components/TranscriptCards";
import {
  annotateNudgedLines,
  appendFinalLine,
  type CoachAutoSelectedEvent,
  type GuidanceCardEvent,
  hasMultipleRemotes,
  isContinuationLine,
  type NudgeEvent,
  numberedCounterpart,
  type ReviewNudge,
  type SpeakerStatsEvent,
  type TranscriptLine,
  type UtteranceEvent,
} from "@/lib/transcript";
import { formatTimestamp } from "@/lib/format";
import { useTranscriptTimestamps } from "@/lib/useTranscriptTimestamps";
import { useActiveSession } from "@/context/ActiveSessionContext";

const DEFAULT_SESSION_TITLE = "Untitled session";

const BUILTIN_CHIP_STYLE: Record<BuiltinMode, string> = {
  discovery: "bg-teal-500/15 text-teal-400",
  sales: "bg-purple-500/15 text-purple-400",
  fundraising: "bg-amber-500/15 text-amber-400",
  general: "bg-slate-500/15 text-slate-400",
};

const BUILTIN_CHIP_LABEL: Record<BuiltinMode, string> = {
  discovery: "Discovery",
  sales: "Sales",
  fundraising: "Fundraising",
  general: "Auto-detect",
};

/** Merge persisted transcript lines with incoming ones (live-streamed or
 *  a fresh hydration batch), de-duped by `id`. Preserves the existing
 *  order and appends anything new; when both sides carry the same id the
 *  incoming line wins (it's the fresher copy — e.g. a hydration re-run,
 *  or a live event that raced the initial DB load). Pure function so
 *  it's covered directly by a unit test rather than through rendering. */
export function mergeTranscript(
  existing: TranscriptLine[],
  incoming: TranscriptLine[],
): TranscriptLine[] {
  if (incoming.length === 0) return existing;

  const incomingById = new Map(incoming.map((l) => [l.id, l]));
  const merged = existing.map((l) => incomingById.get(l.id) ?? l);

  const existingIds = new Set(existing.map((l) => l.id));
  for (const l of incoming) {
    if (!existingIds.has(l.id)) merged.push(l);
  }
  return merged;
}

/** Bottom-pinned transcript drawer. Collapsed = a clickable strip
 *  showing the most recent spoken line. Expanded = a fixed-height
 *  scrollable transcript that overlays the bottom of the viewport
 *  (the coaching feed above is not pushed up). Designed to look like a
 *  Granola-style transcript drawer — click anywhere on the header to
 *  open/close. */
function TranscriptDrawer({
  open,
  onToggle,
  lines,
  nudgesByLineIdx,
  guidanceByLineIdx,
  currentInterim,
  sessionId,
}: {
  open: boolean;
  onToggle: () => void;
  lines: TranscriptLine[];
  nudgesByLineIdx: Map<number, ReviewNudge[]>;
  guidanceByLineIdx: Map<number, GuidanceCardRow[]>;
  currentInterim: UtteranceEvent | null;
  /** Live session row id — enables mid-call "Copy transcript" (utterances
   *  persist as they finalize, so the review-side export renders fine on a
   *  still-running session). Null until the session row resolves. */
  sessionId: string | null;
}): JSX.Element {
  // Ref + auto-scroll-to-bottom for the expanded transcript so newly
  // arriving lines stay visible without the user manually scrolling.
  const expandedScrollRef = useRef<HTMLDivElement>(null);
  const stickRef = useRef(true);
  useEffect(() => {
    const el = expandedScrollRef.current;
    if (!el || !open) return;
    if (stickRef.current) el.scrollTop = el.scrollHeight;
  }, [lines, currentInterim, open]);

  const lastLine = lines[lines.length - 1];
  const tickerSpeaker =
    currentInterim?.speaker ?? lastLine?.speaker ?? "unknown";
  const tickerText = currentInterim?.text ?? lastLine?.text ?? "";
  const multiRemote = hasMultipleRemotes(lines);
  // Shared preference with the review view (same localStorage key); the
  // drawer has no toggle of its own — flip it from a session review.
  const [showTimestamps] = useTranscriptTimestamps();

  // Mid-call copy: same renderer + telemetry path as the review ExportMenu
  // (copySessionExport reads persisted finals, so it captures the call so
  // far). Brief "Copied" confirmation, then back to the idle label.
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">(
    "idle",
  );
  const copyLive = useCallback(async () => {
    if (!sessionId) return;
    try {
      const text = await copySessionExport(sessionId, "transcript_md");
      await writeText(text);
      setCopyState("copied");
    } catch {
      setCopyState("failed");
    }
    window.setTimeout(() => setCopyState("idle"), 1600);
  }, [sessionId]);
  const tickerRemoteLabel =
    currentInterim?.remote_label ?? lastLine?.remoteLabel;

  return (
    <div className="border-t border-border-subtle bg-surface-0/95 backdrop-blur">
      <button
        type="button"
        onClick={onToggle}
        className="flex w-full items-center gap-2 px-4 py-2 text-left transition-colors hover:bg-surface-1/60 sm:gap-3 sm:px-8"
        aria-expanded={open}
        aria-label={open ? "Collapse transcript" : "Expand transcript"}
      >
        <span className="flex-shrink-0 text-[10px] uppercase tracking-widest text-text-faint">
          Transcript
        </span>
        <span className="flex-shrink-0 text-[10px] uppercase tracking-widest text-text-faint">
          {tickerSpeaker === "founder"
            ? "You"
            : tickerSpeaker === "prospect"
              ? numberedCounterpart("Them", tickerRemoteLabel, multiRemote)
              : "—"}
        </span>
        <span
          className={`min-w-0 flex-1 truncate text-xs ${
            currentInterim ? "italic text-text-faint" : "text-text-muted"
          }`}
        >
          {tickerText || (open ? "" : "Click to expand")}
        </span>
        <svg
          width="14"
          height="14"
          viewBox="0 0 14 14"
          fill="none"
          aria-hidden="true"
          className={`flex-shrink-0 text-text-faint transition-transform ${
            open ? "rotate-180" : ""
          }`}
        >
          <path
            d="M3 9l4-4 4 4"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      </button>

      <AnimatePresence initial={false}>
        {open && (
          <motion.div
            key="expanded"
            initial={{ height: 0, opacity: 0 }}
            animate={{ height: "40vh", opacity: 1 }}
            exit={{ height: 0, opacity: 0 }}
            transition={{ duration: 0.22, ease: [0.2, 0.8, 0.2, 1] }}
            className="overflow-hidden border-t border-border-subtle"
          >
            <div
              ref={expandedScrollRef}
              onScroll={(e) => {
                const el = e.currentTarget;
                const distance =
                  el.scrollHeight - el.scrollTop - el.clientHeight;
                stickRef.current = distance < 80;
              }}
              className="h-full overflow-y-auto px-4 py-3 sm:px-8 sm:py-4"
            >
              <div className="mx-auto max-w-3xl space-y-3">
                {lines.length > 0 && (
                  <div className="flex justify-end">
                    <button
                      type="button"
                      onClick={copyLive}
                      disabled={!sessionId || copyState !== "idle"}
                      className="rounded-full border border-border-subtle px-3 py-1 text-[11px] text-text-faint transition-colors hover:text-text-muted disabled:opacity-60"
                    >
                      {copyState === "copied"
                        ? "Copied ✓"
                        : copyState === "failed"
                          ? "Copy failed"
                          : "Copy transcript so far"}
                    </button>
                  </div>
                )}
                {lines.length === 0 && (
                  <div className="py-8 text-center text-xs text-text-faint">
                    Waiting for the first utterance…
                  </div>
                )}
                {lines.map((line, i) => {
                  const lineNudges = nudgesByLineIdx.get(i) ?? [];
                  const lineGuidance = guidanceByLineIdx.get(i) ?? [];
                  // Group a speaker's paragraphs under one label, like the
                  // review surface. Shared helper, NOT an inline speaker
                  // check: it also breaks on a remote-label change, so Them
                  // 2's turn never renders as an unlabeled continuation of
                  // Them 1's block (the live twin of the review-view
                  // collapse fixed in 06c9511).
                  const prevLine = i > 0 ? lines[i - 1]! : null;
                  const isContinuation = isContinuationLine(prevLine, line);
                  return (
                    <div
                      key={i}
                      id={`transcript-line-${i}`}
                      className="grid gap-2 lg:grid-cols-[minmax(0,1fr)_14rem] lg:gap-4"
                    >
                      <div
                        className={`flex gap-3 rounded-md px-2 py-1.5 ${
                          line.nudged
                            ? "border-l-2 border-signal-warn bg-signal-warn/10"
                            : ""
                        }`}
                      >
                        {isContinuation ? (
                          <span
                            className="mt-0.5 w-10 flex-shrink-0"
                            aria-hidden="true"
                          />
                        ) : (
                          <span className="mt-0.5 w-10 flex-shrink-0 text-[10px] uppercase tracking-widest text-text-faint">
                            {line.speaker === "founder"
                              ? "You"
                              : line.speaker === "prospect"
                                ? numberedCounterpart(
                                    "Them",
                                    line.remoteLabel,
                                    multiRemote,
                                  )
                                : "—"}
                          </span>
                        )}
                        <p
                          className={`min-w-0 flex-1 text-xs leading-relaxed ${
                            line.is_final
                              ? "text-text-primary"
                              : "italic text-text-muted"
                          }`}
                        >
                          {line.text}
                        </p>
                        {showTimestamps && !isContinuation && (
                          <span className="mt-0.5 flex-shrink-0 text-[10px] tabular-nums text-text-faint/70">
                            {formatTimestamp(line.t_start)}
                          </span>
                        )}
                      </div>
                      {(lineNudges.length > 0 || lineGuidance.length > 0) && (
                        <aside className="space-y-1">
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
                {currentInterim && (
                  <div className="flex gap-3 px-2 opacity-50">
                    <span className="mt-0.5 w-10 flex-shrink-0 text-[10px] uppercase tracking-widest text-text-faint">
                      {currentInterim.speaker === "founder"
                        ? "You"
                        : numberedCounterpart(
                            "Them",
                            currentInterim.remote_label,
                            multiRemote,
                          )}
                    </span>
                    <p className="text-xs italic leading-relaxed text-text-muted">
                      {currentInterim.text}
                    </p>
                  </div>
                )}
              </div>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

/** localStorage key gating the first-call onboarding nudge. Presence of
 *  any value means "user has already seen it; don't show again." */
const DEMO_NUDGE_FLAG_KEY = "nugget.demoNudgeSeen";

/** Fire a platform-native notification when auto-stop arms. The in-app
 *  banner is the primary surface; this notification covers the case
 *  where the user has alt-tabbed away from Nugget. macOS suppresses the
 *  banner when Nugget is frontmost (which is fine — the in-app banner
 *  is already visible). */
async function notifyAutoStopArmed(
  reason: string,
  secondsLeft: number,
): Promise<void> {
  try {
    let granted = await isPermissionGranted();
    if (!granted) {
      const perm = await requestPermission();
      granted = perm === "granted";
    }
    if (!granted) return;
    await sendNotification({
      title: `${reason} — stopping in ${secondsLeft}s`,
      body: "Open Nugget to keep recording.",
    });
  } catch (e) {
    console.warn("auto-stop native notification failed", e);
  }
}


const EMPTY_MESSAGES_PRE = [
  "Listening…",
  "Waiting for speech…",
  "Coaching nudges will appear here",
];
const EMPTY_MESSAGES_POST = [
  "Transcribing…",
  "Coaching nudges will appear here",
  "Analyzing conversation…",
];

function EmptyCoachingState({ hasTranscript }: { hasTranscript: boolean }) {
  const messages = hasTranscript ? EMPTY_MESSAGES_POST : EMPTY_MESSAGES_PRE;
  const [idx, setIdx] = useState(0);

  useEffect(() => {
    setIdx(0);
  }, [hasTranscript]);

  useEffect(() => {
    const id = setInterval(() => {
      setIdx((prev) => (prev + 1) % messages.length);
    }, 3000);
    return () => clearInterval(id);
  }, [messages]);

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      className="flex flex-col items-center justify-center gap-3 py-24"
    >
      <span className="relative flex h-3 w-3">
        <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-red-400 opacity-75" />
        <span className="relative inline-flex h-3 w-3 rounded-full bg-red-500" />
      </span>
      <AnimatePresence mode="wait">
        <motion.span
          key={`${hasTranscript}-${idx}`}
          initial={{ opacity: 0, y: 4 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: -4 }}
          transition={{ duration: 0.4 }}
          className="text-sm text-text-muted"
        >
          {messages[idx]}
        </motion.span>
      </AnimatePresence>
    </motion.div>
  );
}

export default function LiveSession(): JSX.Element {
  const navigate = useNavigate();
  useParams<{ id: string }>();
  const [searchParams] = useSearchParams();
  const filePath = searchParams.get("file");
  const fileModeParam = searchParams.get("mode");
  const fileMode: SessionMode | null = fileModeParam
    ? sessionModeFromWire(fileModeParam)
    : null;
  const liveSid = searchParams.get("sid");
  const isLive = Boolean(liveSid);
  // Practice sessions ride the live-session surface (same events, same
  // transcript) but stop through their own command and never float the
  // pill overlay (full window only in v1). The URL param covers the
  // normal navigation from /practice; getSession hydration below covers
  // a reload or any other path into the session URL (the row's
  // isPractice flag is the durable carrier).
  const [isPractice, setIsPractice] = useState(
    searchParams.get("practice") === "1",
  );
  // Uncoached practice arm: the coach layer was never spawned, so the
  // coaching feed stays structurally empty — show why instead of the
  // "coaching will appear here" empty state. URL-only (set by /practice);
  // a mid-session reload falls back to the normal empty state, which is
  // cosmetic-only.
  const isUncoachedPractice =
    isPractice && searchParams.get("coached") === "0";
  const isReview = false as const;
  const { refresh: refreshActiveSession } = useActiveSession();

  const [lines, setLines] = useState<TranscriptLine[]>([]);
  const [reviewNudges, setReviewNudges] = useState<ReviewNudge[]>([]);
  const [stats, setStats] = useState<SpeakerStatsEvent | null>(null);
  const [elapsed, setElapsed] = useState(0);
  const [currentInterim, setCurrentInterim] = useState<UtteranceEvent | null>(null);
  const [sessionId, setSessionId] = useState<string | null>(null);
  // Ref mirror for event listeners registered before sessionId resolves
  // (file sessions get their id from a promise) — lets session-scoped
  // events be filtered without re-registering listeners.
  const sessionIdRef = useRef<string | null>(null);
  useEffect(() => { sessionIdRef.current = sessionId; }, [sessionId]);
  const [micMuted, setMicMuted] = useState(false);
  // For live sessions, we verify the session is still actively recording before
  // showing the recording UI. Prevents back-navigation from /audit/:id rendering
  // the recording branch for an already-complete session (the history URL still
  // carries ?sid= even though recording has stopped).
  const [liveSessionVerified, setLiveSessionVerified] = useState(!isLive);
  const [error, setError] = useState<string | null>(null);
  // True when the user chose the compact floating-overlay coaching mode.
  // Hydrated from settings on mount; drives the overlay lifecycle below.
  const [compactMode, setCompactMode] = useState(false);
  // Whether the floating overlay window is currently shown. Tracks the
  // main-window toggle; starts on for compact-mode calls.
  const [overlayVisible, setOverlayVisible] = useState(false);
  // Soft pause: silences both channels (no transcription/coaching) while
  // keeping the session alive. Controllable from the header and overlay.
  const [paused, setPaused] = useState(false);
  // Shown when macOS Screen Recording is off — system audio (the other
  // person) isn't captured, so the call records mic-only.
  const [screenRecMissing, setScreenRecMissing] = useState(false);
  const [degradedReason, setDegradedReason] = useState<
    "screen_recording_denied" | "system_audio_failed" | "mic_failed" | null
  >(null);

  const [title, setTitle] = useState<string>(DEFAULT_SESSION_TITLE);
  const [isEditingTitle, setIsEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState<string>(DEFAULT_SESSION_TITLE);
  const titleInputRef = useRef<HTMLInputElement>(null);

  const [guidanceCards, setGuidanceCards] = useState<GuidanceCardRow[]>([]);
  const [asks, setAsks] = useState<SessionAskRow[]>([]);
  const highlightTimeoutRef = useRef<ReturnType<typeof setTimeout>>();
  // Panel starts closed on live/file; in review we keep it closed by default
  // too — the count badge on the tab signals "there's stuff in here".
  // Bumped by the pill's coaching:focus_ask event to open the ask bar.
  const [askFocusSignal, setAskFocusSignal] = useState(0);
  // Live view defaults to "coaching feed" — nudge + guidance cards are the
  // primary surface, transcript is a secondary toggle. Reduces mental load
  // mid-call by removing the wall-of-text transcript that was previously
  // dominant. The user can still toggle into transcript view when they want
  // to scroll back. Persisted to localStorage so the user's preference
  // sticks across sessions in the same install.
  const [showTranscript, setShowTranscript] = useState(() => {
    try {
      return window.localStorage.getItem("nugget.liveShowTranscript") === "1";
    } catch {
      return false;
    }
  });
  const toggleTranscript = useCallback(() => {
    setShowTranscript((v) => {
      const next = !v;
      try {
        window.localStorage.setItem(
          "nugget.liveShowTranscript",
          next ? "1" : "0",
        );
      } catch {
        /* localStorage unavailable — preference simply won't persist */
      }
      return next;
    });
  }, []);

  const [agendaQuestions, setAgendaQuestions] = useState<AgendaQuestion[]>([]);
  const [sessionMode, setSessionMode] = useState<SessionMode>(fileMode ?? DISCOVERY_MODE);
  const [modeLocked, setModeLocked] = useState(false);
  // Set when the live selector swapped in an ephemeral GENERATED coach:
  // the wire mode stays "general" but the chip shows the generated
  // coach's label. Curated/matched-custom swaps go through setSessionMode
  // instead (their wire mode is real).
  const [autoCoachLabel, setAutoCoachLabel] = useState<string | null>(null);
  // Label + emoji for the active custom mode so the live chip shows the
  // real name (e.g. "VC Pitch Coach") rather than a generic "Custom".
  // Built-ins use the static BUILTIN_CHIP_LABEL map instead.
  const [customModeChip, setCustomModeChip] = useState<{ label: string; emoji: string } | null>(null);

  useEffect(() => {
    if (sessionMode.kind !== "custom") {
      setCustomModeChip(null);
      return;
    }
    let cancelled = false;
    getCustomMode(sessionMode.id)
      .then((m) => {
        if (!cancelled) {
          setCustomModeChip(m ? { label: m.label, emoji: m.emoji } : null);
        }
      })
      .catch(() => {
        if (!cancelled) setCustomModeChip(null);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionMode]);

  // ── Mode confirm banner state ───────────────────────────────────────
  const [showModeBanner, setShowModeBanner] = useState(isLive);
  const [bannerPickerOpen, setBannerPickerOpen] = useState(false);
  const showModeBannerRef = useRef(isLive);
  useEffect(() => { showModeBannerRef.current = showModeBanner; }, [showModeBanner]);

  useEffect(() => {
    if (!showModeBanner) return;
    const t = window.setTimeout(() => setShowModeBanner(false), 3000);
    return () => window.clearTimeout(t);
  }, [showModeBanner, sessionMode]);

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
  /** Which trigger armed the soft-stop banner, so `handleStop` can record
   *  the right `end_reason` regardless of whether the countdown expires or
   *  the user clicks "Stop now". `meeting:ended` and `session:stream_lost`
   *  are both backend/detector-driven → `auto_stop`; `session:cap_reached`
   *  (the 4h watchdog) → `cap`. Defaults to `auto_stop` since that's the
   *  more common of the two non-cap triggers. */
  const autoStopKindRef = useRef<"auto_stop" | "cap">("auto_stop");
  /** Guards the live-mount hydration (transcript/nudges/guidance from the
   *  DB) so it runs exactly once per session id, even if the owning effect
   *  re-fires for unrelated reasons (e.g. React StrictMode's double-invoke
   *  in dev). Re-running hydration is harmless via mergeTranscript's
   *  de-dupe, but it'd needlessly refetch and could flash stale guidance
   *  dismiss-state back in. */
  const hydratedSidRef = useRef<string | null>(null);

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

    startFileSession(filePath, fileMode ?? undefined)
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
    if (isReview) return;
    timerRef.current = setInterval(() => {
      setElapsed((prev) => prev + 1);
    }, 1000);
    return () => clearInterval(timerRef.current);
  }, [isReview]);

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

    let cancelled = false;
    const unlisteners: UnlistenFn[] = [];

    listen<UtteranceEvent>("transcript:utterance", (event) => {
      const u = event.payload;
      // Touch the recent-speech timestamp on every utterance (interim
      // or final) — interim arrivals also imply someone is speaking
      // right now, which is exactly what the guard cares about.
      lastUtteranceAtRef.current = Date.now();
      if (u.is_final && u.text.trim()) {
        setLines((prev) => appendFinalLine(prev, u));
        setCurrentInterim(null);
      } else if (!u.is_final) {
        setCurrentInterim(u);
      }
    }).then((u) => { if (cancelled) u(); else unlisteners.push(u); });

    // Silent coach swap (live selector, flag-gated). The chip quietly
    // reflects the swapped-in coach; no modal or toast — the swap is
    // deliberately non-interruptive. Session-filtered: a stale swap from
    // a previous session's selector must not relabel/lock this one.
    listen<CoachAutoSelectedEvent>("coach:auto_selected", (event) => {
      const swap = event.payload;
      if (swap.session_id !== sessionIdRef.current) return;
      if (swap.generated) {
        setAutoCoachLabel(swap.label);
      } else {
        setSessionMode(sessionModeFromWire(swap.mode));
      }
      setModeLocked(true);
      setShowModeBanner(false);
      setBannerPickerOpen(false);
    }).then((u) => { if (cancelled) u(); else unlisteners.push(u); });

    listen<NudgeEvent>("coach:nudge", (event) => {
      const nudge = event.payload;
      if (!showModeBannerRef.current) setModeLocked(true);
      setReviewNudges((prev) => [
        ...prev,
        {
          id: nudge.id ?? null,
          emoji: nudge.emoji,
          label: nudge.label ?? "",
          text: nudge.text,
          severity: nudge.severity,
          rule: nudge.rule,
          evidenceQuote: nudge.evidence_quote,
          tAnchor: nudge.t_anchor,
        },
      ]);

      // Mark the underlying transcript line so the in-transcript view (when
      // toggled on) still shows the warn-strip on the right utterance. The
      // anchoring logic mirrors the persisted-side version in
      // `annotateNudgedLines`.
      setLines((prev) => {
        if (prev.length === 0) return prev;
        const updated = [...prev];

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

        updated[bestIdx] = { ...updated[bestIdx]!, nudged: true };
        return updated;
      });
    }).then((u) => { if (cancelled) u(); else unlisteners.push(u); });

    listen<SpeakerStatsEvent>("transcript:speaker_stats", (event) => {
      setStats(event.payload);
    }).then((u) => { if (cancelled) u(); else unlisteners.push(u); });

    listen<GuidanceCardEvent>("coach:guidance", (event) => {
      const c = event.payload;
      setGuidanceCards((prev) => [
        ...prev,
        {
          id: c.id,
          kind: c.kind,
          priority: c.priority,
          emoji: c.emoji,
          label: c.label,
          text: c.text,
          evidenceQuote: c.evidenceQuote,
          tAnchor: c.tAnchor,
          createdAt: c.createdAt,
          dismissed: false,
        },
      ]);
    }).then((u) => { if (cancelled) u(); else unlisteners.push(u); });

    listen<string>("session:complete", (event) => {
      const sid = event.payload || sessionId;
      if (sid) navigate(`/session/${sid}`);
    }).then((u) => { if (cancelled) u(); else unlisteners.push(u); });

    // The transcription stream closed mid-call without a stop request
    // (device hiccup, network blip, upstream close). Don't yank the user to
    // a truncated review — everything captured so far is already persisted.
    // Arm the soft-stop banner so they can finalize when ready (or it
    // finalizes itself after the countdown). Always arm regardless of the
    // meeting auto-stop setting: a dead stream isn't the meeting-detector path.
    listen<string>("session:stream_lost", () => {
      autoStopKindRef.current = "auto_stop";
      setAutoStopReason("Recording interrupted — connection lost");
      setAutoStopSeconds(60);
      setAutoStopArmed(true);
      void notifyAutoStopArmed("Recording interrupted — connection lost", 60);
    }).then((u) => { if (cancelled) u(); else unlisteners.push(u); });

    return () => {
      cancelled = true;
      unlisteners.forEach((u) => u());
      if (highlightTimeoutRef.current) clearTimeout(highlightTimeoutRef.current);
    };
  }, [isReview]);

  // Load the persisted title + agenda for live/file sessions once we have an id
  // (review mode hydrates both from getSession above). Also seeds the
  // transcript/nudges/guidance from whatever's already in SQLite, so
  // navigating to this route mid-call (fresh mount, or back-navigation
  // after visiting another route) shows the call's history instead of an
  // empty feed — the live listeners registered above then append on top.
  // Reuses the same getSession(sessionId) call the title/agenda load
  // already made (no separate command); guarded by hydratedSidRef so a
  // second run of this effect for the same sid (e.g. React StrictMode's
  // dev double-invoke) doesn't redundantly refetch.
  useEffect(() => {
    console.log("[Session effect:liveTitleLoad] triggered", { sessionId, isReview });
    if (isReview || !sessionId) return;
    const shouldHydrate = hydratedSidRef.current !== sessionId;
    let cancelled = false;
    getSession(sessionId)
      .then((data) => {
        if (cancelled) return;
        if (data.title) setTitle(data.title);
        if (data.mode) setSessionMode(sessionModeFromWire(data.mode));
        if (data.isPractice) setIsPractice(true);
        if (data.callPlan.length > 0) {
          setAgendaQuestions(
            data.callPlan.map((text, i) => ({
              id: crypto.randomUUID(),
              text,
              covered: data.callPlanCovered[i] ?? false,
            })),
          );
        }
        // If the session is already complete (e.g. back-navigation from
        // /audit/:id via a history URL that still carries ?sid=), redirect
        // to the review page instead of showing a stale recording UI.
        if (data.status === "complete") {
          if (!cancelled) navigate(`/session/${sessionId}`, { replace: true });
          return;
        }
        if (shouldHydrate) {
          hydratedSidRef.current = sessionId;
          setLines((prev) => mergeTranscript(prev, annotateNudgedLines(data)));

          // De-dupe by (rule, tAnchor) rather than id: a live arrival whose
          // DB insert failed has no id (ReviewNudge.id is optional), and the
          // pairing matches what findLineForNudge already treats as "the
          // same nudge".
          const hydrated = data.nudges.map((n) => ({
            id: n.id,
            emoji: n.emoji,
            label: n.label ?? "",
            text: n.text,
            severity: n.severity,
            rule: n.rule,
            evidenceQuote: n.evidenceQuote,
            tAnchor: n.tAnchor,
          }));
          setReviewNudges((prev) => {
            if (prev.length === 0) return hydrated;
            const seen = new Set(prev.map((n) => `${n.rule}|${n.tAnchor}`));
            const merged = [...prev];
            for (const n of hydrated) {
              if (!seen.has(`${n.rule}|${n.tAnchor}`)) merged.push(n);
            }
            return merged;
          });

          setGuidanceCards((prev) => {
            const persisted = data.guidance ?? [];
            if (prev.length === 0) return persisted;
            const seen = new Set(prev.map((c) => c.id));
            const merged = [...prev];
            for (const c of persisted) {
              if (!seen.has(c.id)) merged.push(c);
            }
            return merged;
          });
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
  // Depends on nudges + guidance too, not just transcript lines: a nudge
  // often lands a beat after its transcript line, so without these deps the
  // feed wouldn't scroll to the freshly-rendered nudge card.
  useEffect(() => {
    if (!scrollRef.current || isReview) return;
    if (stickToBottomRef.current) {
      const el = scrollRef.current;
      el.scrollTop = el.scrollHeight;
    }
  }, [lines, currentInterim, reviewNudges, guidanceCards, isReview]);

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
        const ui = (raw as { ui?: { coaching_window_mode?: string } }).ui;
        setCompactMode(ui?.coaching_window_mode === "compact");
      })
      .catch(() => {
        autoStopEnabledRef.current = true;
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Screen Recording check: if it's off, system audio (the other person)
  // isn't captured — the call records mic-only. Surface a banner. Checked
  // on mount and reinforced by the backend's audio:system_audio_unavailable
  // event (which also fires a native notification for compact mode).
  useEffect(() => {
    if (isReview) return;
    let cancelled = false;
    screenRecordingPermitted()
      .then((ok) => {
        if (!cancelled && !ok) setScreenRecMissing(true);
      })
      .catch(() => {});
    const un = listen<{ reason?: string }>("audio:capture_degraded", (e) => {
      const reason = e.payload?.reason;
      if (
        reason === "screen_recording_denied" ||
        reason === "system_audio_failed" ||
        reason === "mic_failed"
      ) {
        setDegradedReason(reason);
      }
      // Only the permission case has a System Settings fix to offer.
      if (reason !== "mic_failed") setScreenRecMissing(true);
    });
    return () => {
      cancelled = true;
      void un.then((u) => u());
    };
  }, [isReview]);

  // Anchor + arm/disarm logic for auto-stop. Reuses the meeting:detected
  // events the meeting_detector already emits (cold_start + live), and
  // listens for the new meeting:ended event to arm the soft-stop banner.
  // Also handles the 4h cap path via session:cap_reached.
  useEffect(() => {
    if (isReview) return;
    let cancelled = false;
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
    }).then((u) => { if (cancelled) u(); else unlisteners.push(u); });

    listen<MeetingEndedPayload>("meeting:ended", (event) => {
      // Practice sessions have no meeting window — an unrelated meeting
      // closing must never arm auto-stop on a roleplay (a quiet thinking
      // moment would sail past the recent-speech guard). Full detector
      // suppression for practice is Pass 5; this gate is the session-side
      // half. The 4h cap below still applies.
      if (isPractice) return;
      if (!autoStopEnabledRef.current) return;
      if (userCancelledAutoStopRef.current) return;
      // The detector only emits meeting:ended for apps it previously
      // detected as real meetings (`fired` map in meeting_detector),
      // so any meeting:ended that arrives here is by definition a
      // real meeting that just ended. We deliberately do NOT require
      // event.payload.app === startedWithRef.current — that anchor was
      // too strict and missed the "user opened Zoom mid-session" /
      // "user closed Zoom right before starting" cases. The
      // recent-speech guard below remains the primary false-positive
      // protection.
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
      const reason = `${event.payload.app === "zoom" ? "Zoom" : event.payload.app === "teams" ? "Teams" : "Meet"} call ended`;
      autoStopKindRef.current = "auto_stop";
      setAutoStopReason(reason);
      setAutoStopSeconds(60);
      setAutoStopArmed(true);
      void notifyAutoStopArmed(reason, 60);
    }).then((u) => { if (cancelled) u(); else unlisteners.push(u); });

    listen<{ hours: number }>("session:cap_reached", (event) => {
      const hrs = event.payload?.hours ?? 4;
      const reason = `Session has been running for ${hrs} hours`;
      autoStopKindRef.current = "cap";
      setAutoStopReason(reason);
      setAutoStopSeconds(60);
      setAutoStopArmed(true);
      void notifyAutoStopArmed(reason, 60);
    }).then((u) => { if (cancelled) u(); else unlisteners.push(u); });

    return () => {
      cancelled = true;
      unlisteners.forEach((u) => u());
    };
  }, [isReview, isPractice]);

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

  /** Display-side segmented transcript: stitch the granular utterances into
   *  readable paragraphs instead of one wall of text (mirrors the review
   *  surface). A new paragraph starts on a speaker change, a pause past
   *  PARA_PAUSE_SEC, or once the current paragraph would run past
   *  SEG_SOFT_CHARS. Raw `lines` stays granular for coach windowing, nudge
   *  anchoring, and DB writes — this is purely a rendering concern. Each
   *  paragraph carries the earliest t_start, the latest t_end, OR-joined
   *  nudged flag, and the concatenated text, so nudge anchoring still maps
   *  each nudge to its exact paragraph. */
  const mergedLines = useMemo<TranscriptLine[]>(() => {
    const PARA_PAUSE_SEC = 2.0;
    const SEG_SOFT_CHARS = 250;
    const out: TranscriptLine[] = [];
    for (const l of lines) {
      const prev = out[out.length - 1];
      if (
        prev &&
        prev.is_final &&
        l.is_final &&
        prev.speaker === l.speaker &&
        l.t_start - prev.t_end < PARA_PAUSE_SEC
      ) {
        const joined = `${prev.text.trim()} ${l.text.trim()}`.replace(/\s+/g, " ");
        if (joined.length <= SEG_SOFT_CHARS) {
          out[out.length - 1] = {
            ...prev,
            text: joined,
            t_end: l.t_end,
            nudged: prev.nudged || l.nudged,
          };
          continue;
        }
      }
      out.push({ ...l });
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
   *  index they anchor to. Dismissed cards vanish from the gutter so the
   *  right margin doesn't accumulate dead cards across a long call. */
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

  /** Return a small window of merged transcript lines around `tAnchor`
   *  so a clicked nudge card can show the context inline. Mirrors the
   *  anchor-resolution rules used elsewhere (containing line wins; else
   *  nearest by |t_end - t_anchor|), then takes 2 lines before and 2
   *  after for ~5 lines of surrounding context. */
  const getContextLines = useCallback(
    (tAnchor: number): TranscriptLine[] => {
      if (tAnchor <= 0 || mergedLines.length === 0) return [];
      let bestIdx = -1;
      const containing = mergedLines.findIndex(
        (l) =>
          l.is_final &&
          l.t_start <= tAnchor &&
          tAnchor <= l.t_end + 0.05,
      );
      if (containing >= 0) {
        bestIdx = containing;
      } else {
        let bestDelta = Infinity;
        mergedLines.forEach((l, i) => {
          if (!l.is_final) return;
          const d = Math.abs(l.t_end - tAnchor);
          if (d < bestDelta) {
            bestDelta = d;
            bestIdx = i;
          }
        });
      }
      if (bestIdx < 0) return [];
      const start = Math.max(0, bestIdx - 2);
      const end = Math.min(mergedLines.length, bestIdx + 3);
      return mergedLines.slice(start, end);
    },
    [mergedLines],
  );

  /** Unified chronological feed of nudges + non-dismissed guidance cards
   *  for the default "coaching feed" view. Sorted ascending by tAnchor so
   *  the most recent coaching lands at the bottom — matches the visual
   *  expectation of a live stream. */
  type CoachingFeedItem =
    | { kind: "nudge"; tAnchor: number; key: string; nudge: ReviewNudge; lagSec: number }
    | { kind: "guidance"; tAnchor: number; key: string; card: GuidanceCardRow };
  const coachingFeed = useMemo<CoachingFeedItem[]>(() => {
    const latestT = lines.length > 0 ? lines[lines.length - 1]!.t_end : 0;
    const items: CoachingFeedItem[] = [];
    reviewNudges.forEach((n, i) => {
      items.push({
        kind: "nudge",
        tAnchor: n.tAnchor,
        key: `n-${i}-${n.tAnchor}`,
        nudge: n,
        lagSec: Math.max(0, latestT - n.tAnchor),
      });
    });
    guidanceCards.forEach((c) => {
      if (c.dismissed) return;
      items.push({
        kind: "guidance",
        tAnchor: c.tAnchor,
        key: `g-${c.id}`,
        card: c,
      });
    });
    return items.sort((a, b) => a.tAnchor - b.tAnchor);
  }, [reviewNudges, guidanceCards, lines]);

  const handleAsk = useCallback(
    async (question: string) => {
      if (!sessionId) throw new Error("no active session");
      const row = await askSession({
        sessionId,
        question,
        origin: "full",
      });
      // Dedupe by id: the coach:ask broadcast (below) also delivers this row,
      // and we append here too for instant feedback.
      setAsks((prev) => (prev.some((a) => a.id === row.id) ? prev : [...prev, row]));
    },
    [sessionId],
  );

  /** `reason` defaults to a manual stop — the AutoStopBanner's `onStop`
   *  passes the tracked `autoStopKindRef` value instead (see below), so a
   *  countdown-driven or cap-driven stop still records the right
   *  `end_reason` even though it funnels through this same handler. */
  const handleStop = useCallback(
    async (reason: EndReason = "user_stop") => {
      if (!sessionId) return;
      clearInterval(timerRef.current);
      try {
        if (isPractice) {
          await stopPracticeSession(sessionId);
        } else if (isLive) {
          await stopLiveSession(sessionId, reason);
        } else {
          await stopFileSession(sessionId);
        }
      } catch {
        // Still navigate even if the stop call fails
      }
      // Real end of the call (manual Stop, or auto-stop routed through this
      // same handler via coaching:request_stop / the AutoStopBanner's onStop)
      // — tear down the overlay here, not on unmount, so navigating away from
      // a still-live call no longer closes the pill. Also restores the main
      // window if compact mode tucked it away, landing the user on the report.
      void closeCoachingOverlay();
      void refreshActiveSession();
      navigate(`/session/${sessionId}`);
    },
    [sessionId, isLive, isPractice, navigate, refreshActiveSession],
  );

  /** Degraded-capture recovery: end this call and immediately start a fresh
   *  one in the same mode, which respawns the ScreenCaptureKit helper. Offered
   *  only for `system_audio_failed`, where no OS setting is the fix. The
   *  already-recorded portion is kept — stop finalises it normally, so the
   *  user loses nothing beyond the seconds spent restarting. */
  const [restarting, setRestarting] = useState(false);
  const handleRestartCall = useCallback(async (): Promise<void> => {
    if (!sessionId || !isLive || restarting) return;
    setRestarting(true);
    clearInterval(timerRef.current);
    try {
      await stopLiveSession(sessionId, "user_stop");
    } catch {
      // Fall through — starting a fresh session is still the useful move.
    }
    try {
      const sid = await startLiveSession({ mode: sessionMode });
      void refreshActiveSession();
      setDegradedReason(null);
      setScreenRecMissing(false);
      navigate(`/session/live?sid=${encodeURIComponent(sid)}`, { replace: true });
    } catch (e) {
      console.error("Failed to restart call:", e);
      void closeCoachingOverlay();
      void refreshActiveSession();
      navigate(`/session/${sessionId}`);
    } finally {
      setRestarting(false);
    }
  }, [
    sessionId,
    isLive,
    restarting,
    sessionMode,
    navigate,
    refreshActiveSession,
  ]);

  // Keep the latest handleStop reachable from the overlay listener below
  // without re-subscribing (which would re-open the overlay).
  const handleStopRef = useRef(handleStop);
  useEffect(() => {
    handleStopRef.current = handleStop;
  }, [handleStop]);

  // Overlay control events stay live for the whole session so the
  // overlay's buttons work whether it was floated by compact-mode start
  // or toggled on manually from the full window: "Ask" → coaching:focus_ask
  // (open the ask panel), "Stop" → coaching:request_stop (normal stop
  // flow, handled by handleStop itself). Deliberately no closeCoachingOverlay
  // in this effect's cleanup — that used to run on every unmount, which
  // included plain navigation (e.g. to /modes), killing the pill even though
  // the call was still live. Teardown now happens only in handleStop, i.e.
  // on a real end of the call, not when this component happens to unmount.
  useEffect(() => {
    if (isReview) return;
    let cancelled = false;
    const unlisteners: UnlistenFn[] = [];

    listen("coaching:focus_ask", () => {
      setAskFocusSignal((n) => n + 1);
    }).then((u) => {
      if (cancelled) u();
      else unlisteners.push(u);
    });

    // Keep the full window's ask list in sync with asks fired from the pill
    // overlay (a separate window). Dedupe by id so the locally-appended row
    // from this window's own handleAsk isn't duplicated.
    listen<SessionAskRow>("coach:ask", (e) => {
      const row = e.payload;
      setAsks((prev) =>
        prev.some((a) => a.id === row.id) ? prev : [...prev, row],
      );
    }).then((u) => {
      if (cancelled) u();
      else unlisteners.push(u);
    });

    listen("coaching:request_stop", () => {
      void handleStopRef.current();
    }).then((u) => {
      if (cancelled) u();
      else unlisteners.push(u);
    });

    listen("coaching:request_pause_toggle", () => {
      handleTogglePauseRef.current();
    }).then((u) => {
      if (cancelled) u();
      else unlisteners.push(u);
    });

    return () => {
      cancelled = true;
      unlisteners.forEach((u) => u());
    };
  }, [isReview]);

  // Compact mode: float the overlay + tuck the main window away when the
  // call starts. LiveSession only mounts for an active session, so
  // compactMode alone gates this. Practice keeps the full window — the
  // pill exists to be unobtrusive beside a real meeting, and practice
  // has no meeting window to make room for.
  useEffect(() => {
    if (isReview || !compactMode || isPractice) return;
    void openCoachingOverlay(Date.now());
    setOverlayVisible(true);
  }, [isReview, compactMode, isPractice]);

  const handleToggleOverlay = useCallback(() => {
    setOverlayVisible((prev) => {
      const next = !prev;
      void setCoachingOverlayVisible(next);
      return next;
    });
  }, []);

  const handleTogglePause = useCallback(() => {
    if (!sessionId) return;
    setPaused((prev) => {
      const next = !prev;
      void setSessionPaused(sessionId, next);
      // Keep the overlay's pause button in sync (separate window).
      void emit("coaching:paused", { paused: next });
      return next;
    });
  }, [sessionId]);
  const handleTogglePauseRef = useRef(handleTogglePause);
  useEffect(() => {
    handleTogglePauseRef.current = handleTogglePause;
  }, [handleTogglePause]);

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
            <span className="relative flex h-2 w-2">
              {!paused && (
                <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-red-400 opacity-75" />
              )}
              <span
                className={`relative inline-flex h-2 w-2 rounded-full ${
                  paused ? "bg-text-faint" : "bg-red-500"
                }`}
              />
            </span>
            <span>{paused ? "Paused" : "Transcribing"}</span>
            <span aria-hidden="true">·</span>
            <span className="font-mono">
              {String(minutes).padStart(2, "0")}:{String(seconds).padStart(2, "0")}
            </span>
            <span aria-hidden="true">·</span>
            <button
              type="button"
              disabled={modeLocked && !showModeBanner}
              onClick={() => {
                if ((modeLocked && !showModeBanner) || !sessionId) return;
                setBannerPickerOpen(true);
              }}
              title={modeLocked && !showModeBanner ? "Mode is locked after coaching starts" : "Click to switch mode"}
              className={`inline-flex items-center rounded-full px-2 py-0.5 text-[10px] font-medium uppercase tracking-wide transition-colors ${
                sessionMode.kind === "builtin" && !autoCoachLabel
                  ? BUILTIN_CHIP_STYLE[sessionMode.id]
                  : "bg-surface-2 text-text-muted"
              } ${modeLocked && !showModeBanner ? "cursor-default opacity-60" : "cursor-pointer hover:opacity-80"}`}
            >
              {sessionMode.kind === "builtin"
                ? (autoCoachLabel ?? BUILTIN_CHIP_LABEL[sessionMode.id])
                : customModeChip
                  ? customModeChip.label
                  : "Custom"}
            </button>
            <span aria-hidden="true">·</span>
            {/* Overlay toggle lives on the left subtitle row so the
                right-side Ask panel (fixed right-0, 360px) can't cover it. */}
            <button
              type="button"
              onClick={handleToggleOverlay}
              title={
                overlayVisible
                  ? "Hide the floating nudge overlay"
                  : "Show the floating nudge overlay"
              }
              className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[10px] font-medium uppercase tracking-wide transition-colors ${
                overlayVisible
                  ? "bg-accent/15 text-accent hover:bg-accent/25"
                  : "bg-surface-2 text-text-muted hover:opacity-80"
              }`}
            >
              <PictureInPicture2 size={11} />
              Overlay {overlayVisible ? "on" : "off"}
            </button>
          </span>
        }
        actions={
          <div className="flex items-center gap-2 sm:gap-3">
            {stats && (
              <span className="hidden text-xs text-text-faint sm:inline">
                You: {Math.round(stats.founder_ratio * 100)}%
              </span>
            )}
            <span className="hidden text-xs text-text-faint sm:inline">
              {lines.filter((l) => l.is_final).length} utterances
            </span>
            {isLive && (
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
            {isLive && (
              <Button
                size="md"
                variant={paused ? "primary" : "secondary"}
                onClick={handleTogglePause}
              >
                {paused ? <Play size={14} /> : <Pause size={14} />}
                {paused ? "Resume" : "Pause"}
              </Button>
            )}
            <Button
              size="md"
              variant="danger-solid"
              onClick={() => void handleStop("user_stop")}
            >
              <Square size={14} fill="currentColor" />
              Stop session
            </Button>
          </div>
        }
      />

      <AutoStopBanner
        armed={autoStopArmed}
        reason={autoStopReason}
        totalSeconds={autoStopSeconds}
        onKeep={() => {
          setAutoStopArmed(false);
          userCancelledAutoStopRef.current = true;
        }}
        onStop={() => {
          setAutoStopArmed(false);
          void handleStop(autoStopKindRef.current);
        }}
      />

      {screenRecMissing && (
        <div className="mx-auto mt-3 flex max-w-2xl items-start gap-3 rounded-lg border border-signal-warn/40 bg-signal-warn/10 px-4 py-3">
          <AlertTriangle size={16} className="mt-0.5 shrink-0 text-signal-warn" />
          <div className="min-w-0 flex-1">
            <div className="text-sm font-medium text-text-primary">
              {degradedReason === "mic_failed"
                ? "Not recording your microphone"
                : "Recording your side only"}
            </div>
            <div className="mt-0.5 text-xs leading-relaxed text-text-muted">
              {degradedReason === "mic_failed"
                ? "Your mic couldn't be captured, so only the other person is being recorded. Check your input device and Microphone permission."
                : degradedReason === "system_audio_failed"
                  ? "System audio couldn't be captured, so only your side is being recorded. Restarting the call may recover it; if it keeps happening, quit and reopen Nugget."
                  : "macOS Screen Recording is off, so the other person isn't being captured. Enable Nugget under Screen Recording, then fully quit and relaunch."}
            </div>
            <div className="mt-2 flex items-center gap-3">
              {degradedReason === "system_audio_failed" ? (
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={restarting}
                  onClick={() => void handleRestartCall()}
                >
                  {restarting ? "Restarting…" : "Restart call"}
                </Button>
              ) : (
                <Button
                  size="sm"
                  variant="secondary"
                  onClick={() =>
                    void (degradedReason === "mic_failed"
                      ? openMicrophoneSettings()
                      : openScreenRecordingSettings())
                  }
                >
                  Open System Settings
                </Button>
              )}
              <button
                type="button"
                onClick={() => setScreenRecMissing(false)}
                className="text-xs text-text-faint underline-offset-2 transition-colors hover:text-text-muted hover:underline"
              >
                Dismiss
              </button>
            </div>
          </div>
        </div>
      )}

      <AnimatePresence>
        {/* Practice keeps the mode it started with — the persona/coach
            pairing is fixed by construction and the report routes by the
            asserted mode (the backend rejects the switch too). */}
        {showModeBanner && isLive && !isPractice && (
          <ModeConfirmBanner
            mode={sessionMode}
            onSwitchRequest={() => setBannerPickerOpen(true)}
            onDismiss={() => setShowModeBanner(false)}
          />
        )}
      </AnimatePresence>

      {/* Live agenda panel — only visible while recording is active */}
      {isLive && (
        <AgendaPanel
          questions={agendaQuestions}
          sessionId={sessionId}
          onQuestionsChange={setAgendaQuestions}
        />
      )}

      {/* Primary: coaching feed. Nudge + guidance cards are always the
          dominant element; opening the transcript drawer below does NOT
          reflow this region. */}
      <div
        ref={scrollRef}
        onScroll={handleScroll}
        className="min-h-0 flex-1 overflow-y-auto px-4 py-4 sm:px-8 sm:py-6"
      >
        <div className="mx-auto max-w-2xl space-y-3">
          {coachingFeed.length === 0 && !showDemoNudge && (
            isUncoachedPractice ? (
              <div className="rounded-lg border border-border-subtle bg-surface-1 px-5 py-4 text-center">
                <p className="text-sm font-medium text-text-primary">
                  Uncoached practice
                </p>
                <p className="mt-1 text-xs leading-relaxed text-text-muted">
                  Live coaching is off for this session — just you and them.
                  Your report and delivery metrics still land afterward.
                </p>
              </div>
            ) : (
              <EmptyCoachingState hasTranscript={lines.length > 0} />
            )
          )}
          {showDemoNudge && (
            <motion.div
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0 }}
              transition={{ delay: 1.5, duration: 0.4 }}
            >
              <DemoNudgeCard onDismiss={() => setShowDemoNudge(false)} />
            </motion.div>
          )}
          <AnimatePresence initial={false}>
            {coachingFeed.map((item) =>
              item.kind === "nudge" ? (
                <LiveNudgeCard
                  key={item.key}
                  nudge={item.nudge}
                  lagSec={item.lagSec}
                  getContext={getContextLines}
                />
              ) : (
                <LiveGuidanceCard key={item.key} card={item.card} />
              ),
            )}
          </AnimatePresence>
        </div>
      </div>

      {/* Transcript drawer pinned to the bottom. Header is always visible
          and clickable — that's the Granola-style affordance the user
          asked for. Expanded body slides up with a scrollable transcript
          list. Reflowing the nudge feed is deliberately avoided: the
          drawer overlays a height cap on the page bottom, never moves
          the cards above. */}
      <TranscriptDrawer
        open={showTranscript}
        onToggle={toggleTranscript}
        lines={mergedLines}
        nudgesByLineIdx={nudgesByLineIdx}
        guidanceByLineIdx={guidanceByLineIdx}
        currentInterim={currentInterim}
        sessionId={sessionId}
      />

      {/* One ask surface, same component as the review page. The
          highest-priority live card pins above the input: the transcript
          gutter still carries every card, but that scrolls away mid-call,
          and this is what the slide-in panel's pin board used to do. The
          overlay toggle is NOT passed — it already lives unconditionally in
          the header subtitle row. */}
      <AskBar
        sessionId={sessionId}
        asks={asks}
        onAsk={handleAsk}
        endedAt={null}
        focusSignal={askFocusSignal}
        onHistoryOpened={() => {
          void recordReportSurfaceOpened("ask_history").catch(() => {});
        }}
      />

      <ModePickerModal
        open={bannerPickerOpen}
        currentMode={sessionMode}
        offerSavedPlans={false}
        onSelect={({ mode }) => {
          if (!sessionId) return;
          setBannerPickerOpen(false);
          if (!sessionModeEquals(mode, sessionMode)) {
            const previous = sessionMode;
            setSessionMode(mode);
            switchSessionMode(sessionId, mode).catch(() => setSessionMode(previous));
            setShowModeBanner(true);
          } else {
            setShowModeBanner(false);
          }
        }}
        onCancel={() => setBannerPickerOpen(false)}
      />
    </div>
  );
}
