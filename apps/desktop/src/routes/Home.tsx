import { useEffect, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { motion } from "framer-motion";
import { getApiKeyStatus, startLiveSession } from "@/lib/ipc";
import Button from "@/components/Button";

export default function Home(): JSX.Element {
  const navigate = useNavigate();
  const [missingKeys, setMissingKeys] = useState<string[]>([]);

  useEffect(() => {
    getApiKeyStatus()
      .then((status) => {
        const missing: string[] = [];
        if (!status.deepgram.set) missing.push("Deepgram");
        if (!status.anthropic.set) missing.push("Anthropic");
        setMissingKeys(missing);
      })
      .catch(() => {});
  }, []);

  const [starting, setStarting] = useState(false);

  async function handleStartSession(): Promise<void> {
    setStarting(true);
    try {
      const sid = await startLiveSession();
      navigate(`/session/live?sid=${encodeURIComponent(sid)}`);
    } catch (e) {
      setStarting(false);
      // Surface the error so the user sees it
      console.error("Failed to start live session:", e);
    }
  }

  return (
    <div className="flex min-h-screen flex-col items-center justify-center bg-surface-0 px-8">
      <motion.div
        initial={{ opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.4, ease: [0.2, 0.8, 0.2, 1] }}
        className="flex max-w-md flex-col items-center text-center"
      >
        <div className="mb-8 flex items-center gap-2 text-text-faint">
          <span className="h-1.5 w-1.5 rounded-full bg-accent" />
          <span className="text-[10px] uppercase tracking-[0.24em]">
            Discovery
          </span>
        </div>
        <h1 className="font-serif text-4xl leading-tight text-text-primary">
          Ready when you are.
        </h1>
        <p className="mt-4 text-sm leading-relaxed text-text-muted">
          Start a session before your call. Discovery listens silently, coaches
          you on discovery best practices in real time, and produces a
          Methodology Audit when you hang up.
        </p>

        {missingKeys.length > 0 && (
          <Link
            to="/settings"
            className="mt-8 flex items-center gap-3 rounded-lg border border-signal-warn/30 bg-signal-warn/10 px-5 py-3 text-sm text-signal-warn transition-colors hover:bg-signal-warn/20"
          >
            <span className="text-lg">&#x26A0;</span>
            <span>
              {missingKeys.join(" and ")} API{" "}
              {missingKeys.length === 1 ? "key" : "keys"} not set.{" "}
              <span className="underline">Add in Settings</span>
            </span>
          </Link>
        )}

        <div className="mt-8 flex items-center gap-3">
          <Button
            size="lg"
            variant="primary"
            disabled={missingKeys.length > 0 || starting}
            onClick={handleStartSession}
          >
            {starting ? "Starting..." : "Start session"}
          </Button>
        </div>
        {missingKeys.length > 0 && (
          <p className="mt-2 text-xs text-text-faint">
            Add API keys above to enable sessions
          </p>
        )}

        <div className="mt-10 flex items-center gap-6">
          <Link
            to="/settings"
            className="text-xs uppercase tracking-[0.12em] text-text-faint hover:text-text-muted"
          >
            Settings
          </Link>
          <Link
            to="/audit/demo"
            className="text-xs uppercase tracking-[0.12em] text-text-faint hover:text-text-muted"
          >
            Demo audit
          </Link>
        </div>
      </motion.div>
    </div>
  );
}
