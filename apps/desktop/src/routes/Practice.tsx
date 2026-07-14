import { useState } from "react";
import { useNavigate } from "react-router-dom";
import { motion } from "framer-motion";
import { Headphones } from "lucide-react";
import Button from "@/components/Button";
import ModeBadge from "@/components/ModeBadge";
import { startPracticeSession } from "@/lib/ipc";

/**
 * Practice Mode setup (Pass 1 — walking skeleton): one hardcoded
 * archetype persona against the fundraising coach. The full setup flow
 * (persona picker, create-your-own, mode picker, coached/uncoached
 * cards) arrives in Pass 2.
 */
export default function Practice(): JSX.Element {
  const navigate = useNavigate();
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function handleStart(): Promise<void> {
    if (starting) return;
    setStarting(true);
    setError(null);
    try {
      const sid = await startPracticeSession();
      navigate(`/session/live?sid=${encodeURIComponent(sid)}&practice=1`);
    } catch (e) {
      setStarting(false);
      setError(String(e));
      console.error("Failed to start practice session:", e);
    }
  }

  return (
    <div className="flex flex-col items-center bg-surface-0 px-8 pt-16 pb-12">
      <motion.div
        initial={{ opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.4, ease: [0.2, 0.8, 0.2, 1] }}
        className="flex w-full max-w-md flex-col items-center text-center"
      >
        <h1 className="font-serif text-4xl leading-tight text-text-primary">
          Practice your pitch.
        </h1>
        <p className="mt-4 text-sm leading-relaxed text-text-muted">
          A spoken roleplay against an AI counterpart. Talk like it&apos;s a
          real call — it listens, pushes back, and stays quiet while you
          think. Interrupt it any time by talking over it.
        </p>

        {/* Pass 1: the single archetype. Persona cards come in Pass 2. */}
        <div className="mt-8 w-full rounded-lg border border-border-subtle bg-surface-1 px-5 py-4 text-left">
          <div className="flex items-center justify-between">
            <div className="text-sm font-medium text-text-primary">
              Skeptical seed VC
            </div>
            <ModeBadge mode="fundraising" size="sm" />
          </div>
          <p className="mt-2 text-xs leading-relaxed text-text-muted">
            A partner who takes six pitches a day. Direct, skeptical, and
            fair — brings evidence and they lean in; bring buzzwords and
            they lose interest. Coached by the fundraising coach, with the
            usual report afterward.
          </p>
        </div>

        {/* Headphones strongly recommended: on speakers the counterpart's
            voice re-enters the mic; the echo ladder handles it, but
            headphones make turn-taking crisper. */}
        <div className="mt-4 flex w-full items-start gap-3 rounded-lg border border-border-subtle bg-surface-1 px-4 py-3 text-left">
          <Headphones size={16} className="mt-0.5 shrink-0 text-text-muted" />
          <p className="text-xs leading-relaxed text-text-muted">
            Headphones recommended. On speakers the counterpart can hear
            itself through your mic — it&apos;ll cope, but turn-taking is
            crisper on headphones.
          </p>
        </div>

        <div className="mt-8">
          <Button size="lg" variant="primary" disabled={starting} onClick={handleStart}>
            {starting ? "Starting…" : "Start practice"}
          </Button>
        </div>

        {error && (
          <p className="mt-4 text-xs leading-relaxed text-signal-warn">
            {error}
          </p>
        )}
      </motion.div>
    </div>
  );
}
