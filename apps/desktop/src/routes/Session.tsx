import { useEffect, useRef, useState, useCallback } from "react";
import { useNavigate, useParams, useSearchParams } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { startFileSession, stopFileSession, stopLiveSession } from "@/lib/ipc";
import Button from "@/components/Button";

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

export default function Session(): JSX.Element {
  const navigate = useNavigate();
  const { id } = useParams<{ id: string }>();
  const [searchParams] = useSearchParams();
  const filePath = searchParams.get("file");
  const liveSid = searchParams.get("sid");
  const isLive = Boolean(liveSid);

  const [lines, setLines] = useState<TranscriptLine[]>([]);
  const [activeNudge, setActiveNudge] = useState<NudgeEvent | null>(null);
  const [stats, setStats] = useState<SpeakerStatsEvent | null>(null);
  const [elapsed, setElapsed] = useState(0);
  const [currentInterim, setCurrentInterim] = useState<UtteranceEvent | null>(null);
  const [sessionComplete, setSessionComplete] = useState(false);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const scrollRef = useRef<HTMLDivElement>(null);
  const timerRef = useRef<ReturnType<typeof setInterval>>();
  const nudgeTimeoutRef = useRef<ReturnType<typeof setTimeout>>();

  // Start the file session on mount (live sessions are already started by Home)
  useEffect(() => {
    if (isLive) {
      // Live session was already started by Home.tsx — just store the sid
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
  }, [filePath, isLive, liveSid]);

  // Elapsed timer
  useEffect(() => {
    if (sessionComplete) return;
    timerRef.current = setInterval(() => {
      setElapsed((prev) => prev + 1);
    }, 1000);
    return () => clearInterval(timerRef.current);
  }, [sessionComplete]);

  // Listen for Tauri events
  useEffect(() => {
    const unlisteners: UnlistenFn[] = [];

    listen<UtteranceEvent>("transcript:utterance", (event) => {
      const u = event.payload;
      if (u.is_final && u.text.trim()) {
        setLines((prev) => {
          // Deduplicate: skip if this text is the same as or a substring of the last line
          if (prev.length > 0) {
            const lastText = prev[prev.length - 1].text.trim();
            const newText = u.text.trim();
            if (lastText === newText) return prev;
            if (lastText.includes(newText)) return prev;
            // If new text contains the last line, replace it (longer version)
            if (newText.includes(lastText)) {
              const updated = [...prev];
              updated[updated.length - 1] = { ...u, nudged: prev[prev.length - 1].nudged };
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

      // Find the line whose text best matches the evidence quote and mark it
      setLines((prev) => {
        if (prev.length === 0) return prev;
        const updated = [...prev];
        const quote = nudge.evidence_quote?.toLowerCase() ?? "";
        let bestIdx = updated.length - 1;
        if (quote) {
          for (let i = updated.length - 1; i >= Math.max(0, updated.length - 15); i--) {
            if (updated[i].text.toLowerCase().includes(quote.slice(0, 30))) {
              bestIdx = i;
              break;
            }
          }
        }
        updated[bestIdx] = { ...updated[bestIdx], nudged: true };
        return updated;
      });

      // Auto-dismiss after 10 seconds
      if (nudgeTimeoutRef.current) clearTimeout(nudgeTimeoutRef.current);
      nudgeTimeoutRef.current = setTimeout(() => setActiveNudge(null), 10000);
    }).then((u) => unlisteners.push(u));

    listen<SpeakerStatsEvent>("transcript:speaker_stats", (event) => {
      setStats(event.payload);
    }).then((u) => unlisteners.push(u));

    listen<string>("session:complete", () => {
      setSessionComplete(true);
      clearInterval(timerRef.current);
    }).then((u) => unlisteners.push(u));

    return () => {
      unlisteners.forEach((u) => u());
      if (nudgeTimeoutRef.current) clearTimeout(nudgeTimeoutRef.current);
    };
  }, []);

  // Auto-scroll on new lines, interim updates, and nudges
  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTo({ top: scrollRef.current.scrollHeight, behavior: "smooth" });
    }
  }, [lines, currentInterim, activeNudge]);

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

  if (!filePath && !isLive && id !== "demo") {
    return (
      <div className="flex min-h-screen flex-col items-center justify-center bg-surface-0 px-8">
        <div className="max-w-md text-center">
          <h2 className="text-lg font-medium text-text-primary">No audio file selected</h2>
          <p className="mt-2 text-sm text-text-muted">Go back and pick an audio file to analyze.</p>
          <Button size="sm" variant="secondary" className="mt-6" onClick={() => navigate("/")}>
            Back to home
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="flex min-h-screen flex-col bg-surface-0">
      <header className="sticky top-0 z-10 flex items-center justify-between border-b border-border-subtle bg-surface-0/80 px-8 py-3 backdrop-blur">
        <div className="flex items-center gap-3">
          {!sessionComplete ? (
            <span className="relative flex h-2.5 w-2.5">
              <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-red-400 opacity-75" />
              <span className="relative inline-flex h-2.5 w-2.5 rounded-full bg-red-500" />
            </span>
          ) : (
            <span className="relative flex h-2.5 w-2.5">
              <span className="relative inline-flex h-2.5 w-2.5 rounded-full bg-green-500" />
            </span>
          )}
          <span className="text-xs font-medium text-text-primary">
            {sessionComplete ? "Complete" : "Transcribing"}
          </span>
          <span className="font-mono text-xs text-text-faint">
            {String(minutes).padStart(2, "0")}:{String(seconds).padStart(2, "0")}
          </span>
        </div>
        <div className="flex items-center gap-3">
          {stats && (
            <span className="text-xs text-text-faint">
              You: {Math.round(stats.founder_ratio * 100)}%
            </span>
          )}
          <span className="text-xs text-text-faint">{lines.filter((l) => l.is_final).length} utterances</span>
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

      <div ref={scrollRef} className="flex-1 overflow-y-auto px-8 py-6">
        <div className="mx-auto max-w-2xl space-y-4">
          {lines.length === 0 && !sessionComplete && (
            <motion.div
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              className="py-20 text-center text-sm text-text-faint"
            >
              Connecting to Deepgram... transcript will appear as audio streams.
            </motion.div>
          )}
          {lines.map((line, i) => (
            <motion.div
              key={i}
              initial={{ opacity: 0, y: 6 }}
              animate={{ opacity: 1, y: 0 }}
              transition={{ duration: 0.25 }}
              className={`flex gap-3 rounded-lg px-3 py-2 transition-colors ${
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
          ))}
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
              <div className="mt-2 text-xs text-text-faint">
                {activeNudge.severity === "suggestion" ? "Discovery suggestion" : "Mom Test violation"}
              </div>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
