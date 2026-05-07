import { useEffect, useState } from "react";
import { motion } from "framer-motion";
import Button from "@/components/Button";

interface AutoStopBannerProps {
  /** Whether the banner is currently armed (countdown running). */
  armed: boolean;
  /** Reason shown in the banner copy — "Meeting closed" / "Session at 4 hours". */
  reason: string;
  /** Total duration of the countdown in seconds. */
  totalSeconds: number;
  /** Called when the user clicks "Keep recording". */
  onKeep: () => void;
  /** Called when the user clicks "Stop now" OR when the countdown elapses. */
  onStop: () => void;
}

/**
 * Soft-stop countdown banner. Used by both the meeting-ended auto-stop
 * path and the 4h hard-cap path. Renders a sticky strip below the live
 * header with a progress bar and Keep / Stop buttons.
 *
 * The banner is the user's last line of defense against a false-positive
 * auto-stop, so its affordance has to be unmistakable: clear copy, large
 * "Keep recording" button, and a visible countdown so the user knows
 * how long they have. Manual "Stop session" in the header continues to
 * work independently — this banner doesn't gate it.
 */
export default function AutoStopBanner({
  armed,
  reason,
  totalSeconds,
  onKeep,
  onStop,
}: AutoStopBannerProps): JSX.Element | null {
  const [secondsLeft, setSecondsLeft] = useState(totalSeconds);

  // Reset the counter whenever we re-arm (e.g. detector re-fires).
  useEffect(() => {
    if (armed) setSecondsLeft(totalSeconds);
  }, [armed, totalSeconds]);

  // Tick down once per second while armed; fire onStop on zero. The
  // parent owns the actual stop logic — this hook only signals.
  useEffect(() => {
    if (!armed) return;
    if (secondsLeft <= 0) {
      onStop();
      return;
    }
    const t = window.setTimeout(() => setSecondsLeft((s) => s - 1), 1000);
    return () => window.clearTimeout(t);
  }, [armed, secondsLeft, onStop]);

  if (!armed) return null;

  const pct = Math.max(
    0,
    Math.min(100, ((totalSeconds - secondsLeft) / totalSeconds) * 100),
  );

  return (
    <motion.div
      initial={{ opacity: 0, y: -8 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: -8 }}
      className="sticky top-0 z-30 border-b border-brand/40 bg-brand/10"
    >
      <div className="mx-auto flex max-w-6xl items-center justify-between gap-4 px-8 py-3">
        <div className="min-w-0 flex-1">
          <p className="text-sm text-text-primary">
            <span className="font-semibold">{reason}</span>{" "}
            <span className="text-text-muted">
              — stopping recording in {secondsLeft}s.
            </span>
          </p>
        </div>
        <div className="flex flex-shrink-0 items-center gap-2">
          <Button size="sm" variant="primary" onClick={onKeep}>
            Keep recording
          </Button>
          <Button size="sm" variant="secondary" onClick={onStop}>
            Stop now
          </Button>
        </div>
      </div>
      <div
        className="h-[2px] bg-brand transition-[width] duration-1000 ease-linear"
        style={{ width: `${pct}%` }}
        aria-hidden="true"
      />
    </motion.div>
  );
}
