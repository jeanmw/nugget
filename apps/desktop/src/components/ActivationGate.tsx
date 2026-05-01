import { useState } from "react";
import { motion } from "framer-motion";
import Button from "@/components/Button";
import { activateWithCode } from "@/lib/ipc";

interface ActivationGateProps {
  onActivated: () => void;
}

/// Pickaxe SVG — minimal echo of the gold-rush brand cue from the
/// marketing site. Sized 44px, gold (#e8b931) on dark. Geometry:
/// the head is a tilted bar with two pointed tips at top-right; the
/// handle drops down-left from underneath.
function PickaxeIcon(): JSX.Element {
  return (
    <svg
      width="44"
      height="44"
      viewBox="0 0 24 24"
      fill="none"
      stroke="#e8b931"
      strokeWidth="1.6"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M14 4 L20 10" />
      <path d="M16 2 L22 8" />
      <path d="M8 8 C 12 4, 18 4, 22 8" />
      <path d="M10 10 L4 16 L8 20 L14 14" />
    </svg>
  );
}

export default function ActivationGate({
  onActivated,
}: ActivationGateProps): JSX.Element {
  const [email, setEmail] = useState("");
  const [code, setCode] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function handleSubmit(e: React.FormEvent): Promise<void> {
    e.preventDefault();
    if (submitting) return;
    if (!email.trim() || !code.trim()) {
      setError("Both email and activation code are required.");
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await activateWithCode(email.trim().toLowerCase(), code.trim());
      onActivated();
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      // Backend collapses unknown_code / wrong_email / expired into a
      // single 401 / invalid_activation. Surface a generic message so
      // we don't leak which field was wrong.
      if (msg.includes("too_many_attempts")) {
        setError(
          "Too many attempts on this code. Ask the admin for a new invite.",
        );
      } else if (msg.includes("invalid_activation")) {
        setError(
          "Couldn't verify that email + code combination. Double-check the code in your invite email, then try again.",
        );
      } else {
        setError(`Activation failed: ${msg}`);
      }
      setSubmitting(false);
    }
  }

  return (
    <div className="fixed inset-0 z-[100] flex items-center justify-center bg-surface-0">
      <motion.div
        initial={{ opacity: 0, scale: 0.97, y: 6 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        transition={{ type: "spring", stiffness: 380, damping: 32 }}
        className="flex w-[480px] flex-col rounded-xl border border-border-subtle bg-surface-1 shadow-2xl shadow-black/40"
      >
        <div className="flex flex-col items-center px-8 pt-8 pb-2">
          <PickaxeIcon />
          <h2
            className="mt-4 text-2xl font-bold text-text-primary"
            style={{ fontFamily: "Playfair Display, Georgia, serif" }}
          >
            Stake your claim
          </h2>
          <p className="mt-2 text-center text-[13px] leading-normal text-text-faint">
            Nugget is in private beta. Enter the email + activation code from
            your invite to unlock the app.
          </p>
        </div>

        <form onSubmit={(e) => void handleSubmit(e)} className="px-8 pb-8 pt-6">
          <label className="block">
            <span className="text-[12px] font-medium text-text-muted">
              Email
            </span>
            <input
              type="email"
              autoComplete="email"
              autoFocus
              required
              value={email}
              onChange={(e) => setEmail(e.target.value)}
              placeholder="you@example.com"
              className="mt-1 w-full rounded border border-border-subtle bg-surface-0 px-3 py-2 text-[13px] text-text-primary placeholder-text-faint focus:border-border-strong focus:outline-none focus:ring-1 focus:ring-border-strong"
            />
          </label>

          <label className="mt-4 block">
            <span className="text-[12px] font-medium text-text-muted">
              Activation code
            </span>
            <input
              type="text"
              required
              value={code}
              onChange={(e) => setCode(e.target.value)}
              placeholder="XXXX-XXXX-XXXX-XXXX-XXXX-XXXX"
              spellCheck={false}
              autoCapitalize="characters"
              autoCorrect="off"
              className="mt-1 w-full rounded border border-border-subtle bg-surface-0 px-3 py-2 font-mono text-[13px] text-text-primary placeholder-text-faint focus:border-border-strong focus:outline-none focus:ring-1 focus:ring-border-strong"
              style={{ letterSpacing: "0.05em" }}
            />
          </label>

          {error ? (
            <p className="mt-4 text-[12px] leading-normal text-red-400">
              {error}
            </p>
          ) : null}

          <div className="mt-6 flex items-center justify-end">
            <Button
              variant="primary"
              size="sm"
              disabled={submitting || !email.trim() || !code.trim()}
            >
              {submitting ? "Activating…" : "Activate"}
            </Button>
          </div>

          <p className="mt-6 text-center text-[11px] leading-relaxed text-text-faint">
            Don&rsquo;t have a code?{" "}
            <a
              href="https://nugget.rocks/#download"
              target="_blank"
              rel="noopener noreferrer"
              className="underline hover:text-text-muted"
            >
              Request beta access
            </a>
          </p>
        </form>
      </motion.div>
    </div>
  );
}
