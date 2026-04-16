import { AnimatePresence, motion } from "framer-motion";
import type { Nudge } from "@/lib/types";

interface PillProps {
  recording: boolean;
  elapsedSec: number;
  nudge: Nudge | null;
}

function formatElapsed(seconds: number): string {
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m.toString().padStart(2, "0")}:${s.toString().padStart(2, "0")}`;
}

const severityColor: Record<Nudge["severity"], string> = {
  critical: "var(--color-signal-critical)",
  warn: "var(--color-signal-warn)",
  info: "var(--color-accent)",
};

export default function Pill({
  recording,
  elapsedSec,
  nudge,
}: PillProps): JSX.Element {
  return (
    <motion.div
      initial={{ opacity: 0, y: -12, scale: 0.96 }}
      animate={{ opacity: 1, y: 0, scale: 1 }}
      exit={{ opacity: 0, y: -8, scale: 0.98 }}
      transition={{ duration: 0.22, ease: [0.2, 0.8, 0.2, 1] }}
      className="flex h-[64px] w-[304px] items-center gap-3 rounded-full bg-surface-1/90 px-4 shadow-pill backdrop-blur-xl"
      style={{
        borderTop: "1px solid rgba(255,255,255,0.06)",
      }}
    >
      <div className="flex items-center gap-2 pl-1">
        <span
          className={`rec-dot h-2 w-2 rounded-full ${
            recording ? "" : "opacity-30"
          }`}
          style={{
            backgroundColor: recording
              ? "var(--color-signal-critical)"
              : "var(--color-text-faint)",
            animationPlayState: recording ? "running" : "paused",
          }}
        />
        <span className="font-mono text-[11px] tabular-nums text-text-muted">
          {formatElapsed(elapsedSec)}
        </span>
      </div>

      <div className="h-6 w-px bg-border-subtle" />

      <div className="min-w-0 flex-1">
        <AnimatePresence mode="wait">
          {nudge ? (
            <motion.div
              key={nudge.id}
              initial={{ opacity: 0, y: 6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -6 }}
              transition={{ duration: 0.18 }}
              className="flex items-center gap-2"
            >
              <span
                className="h-1.5 w-1.5 shrink-0 rounded-full"
                style={{ backgroundColor: severityColor[nudge.severity] }}
              />
              <span className="truncate text-[13px] font-medium leading-tight text-text-primary">
                {nudge.headline}
              </span>
            </motion.div>
          ) : (
            <motion.div
              key="idle"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              className="truncate text-[12px] text-text-faint"
            >
              listening
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </motion.div>
  );
}
