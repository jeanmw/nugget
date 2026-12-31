import { useState } from "react";
import { motion } from "framer-motion";
import Button from "@/components/Button";
import { activateWithCode } from "@/lib/ipc";

interface ActivationGateProps {
  onActivated: () => void;
}

function PickaxeIcon(): JSX.Element {
  return (
    <svg
      width="56"
      height="56"
      viewBox="0 0 340 336"
      preserveAspectRatio="xMidYMid meet"
      aria-hidden="true"
    >
      <g transform="translate(0,336) scale(0.1,-0.1)" fill="#e8b931" stroke="none">
        <path d="M1223 3063 c-9 -3 -13 -27 -13 -69 0 -54 3 -64 18 -64 20 0 89 -23 98 -33 4 -4 17 -7 29 -7 11 0 25 -4 31 -8 5 -5 41 -21 79 -37 39 -16 97 -45 130 -64 33 -20 73 -42 88 -50 15 -8 27 -18 27 -23 0 -4 5 -8 11 -8 6 0 16 -6 24 -12 7 -7 30 -27 51 -44 48 -39 100 -89 137 -132 34 -40 117 -167 117 -180 0 -5 9 -17 20 -27 28 -26 25 -38 -20 -81 -40 -38 -50 -70 -29 -91 11 -11 -21 -44 -270 -278 -47 -44 -162 -154 -256 -246 -93 -91 -224 -217 -289 -280 -66 -62 -161 -154 -212 -204 -50 -49 -178 -173 -285 -275 -255 -244 -289 -279 -289 -297 0 -9 41 -58 92 -109 69 -70 99 -94 118 -94 20 0 54 31 155 137 72 75 196 205 276 288 81 82 189 195 240 249 52 55 160 167 240 250 81 83 184 191 230 240 143 152 426 436 434 436 5 0 17 -7 26 -16 17 -15 21 -15 41 -1 13 8 33 24 45 36 28 27 80 27 113 1 14 -11 29 -20 33 -20 5 0 14 -6 21 -12 7 -7 34 -31 60 -52 64 -54 276 -307 276 -330 0 -4 14 -27 30 -51 17 -24 30 -46 30 -50 0 -4 14 -26 30 -50 17 -24 30 -46 30 -50 0 -3 8 -18 18 -32 9 -15 38 -65 63 -112 46 -85 78 -118 66 -70 -30 128 -40 166 -48 181 -5 10 -9 25 -9 35 0 15 -12 58 -30 108 -4 11 -20 58 -35 105 -33 99 -129 304 -155 330 -3 3 -11 16 -18 30 -39 76 -188 248 -272 314 -22 17 -30 29 -23 32 26 11 73 63 73 81 0 10 -32 49 -70 87 l-70 70 -51 -50 c-47 -46 -51 -48 -61 -30 -20 36 -91 106 -152 152 -34 25 -69 52 -79 60 -9 8 -20 14 -23 14 -3 0 -18 8 -32 19 -54 38 -346 188 -489 252 -24 11 -62 28 -85 38 -78 34 -113 49 -158 67 -25 9 -49 20 -55 24 -5 4 -16 5 -22 3z m277 -160 c177 -77 283 -129 440 -216 95 -53 250 -167 316 -233 35 -35 69 -64 76 -64 7 0 32 14 56 30 48 32 50 31 108 -30 30 -31 30 -35 -1 -72 -42 -49 -35 -66 74 -176 137 -138 241 -298 321 -492 17 -41 35 -84 40 -95 17 -41 42 -135 38 -146 -2 -6 -34 38 -71 98 -63 104 -112 174 -167 237 -66 78 -137 153 -160 171 -14 10 -27 23 -30 27 -8 11 -80 58 -80 52 0 -3 -7 1 -15 10 -31 31 -85 31 -141 2 -29 -15 -63 -27 -76 -26 -58 5 -31 28 -328 -276 -347 -356 -451 -464 -447 -464 2 0 -50 -55 -117 -123 -67 -68 -170 -175 -231 -238 -364 -381 -461 -479 -474 -479 -22 0 -151 131 -151 152 0 14 284 308 297 308 3 0 140 132 448 431 301 293 348 339 492 474 324 306 343 327 343 369 0 28 8 47 30 73 42 48 39 80 -16 172 -65 107 -95 144 -192 240 -82 80 -265 211 -297 211 -8 0 -15 4 -15 9 0 5 -26 19 -57 31 -32 13 -63 27 -69 32 -6 4 -42 19 -80 32 -100 35 -104 37 -104 53 0 20 12 16 240 -84z" />
      </g>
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
    const trimmedCode = code.trim();
    if (trimmedCode.length > 64) {
      setError(
        `Activation code is too long (${trimmedCode.length} characters). The code in your invite email is at most 64 characters — double-check you didn't paste any extra text around it.`,
      );
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await activateWithCode(email.trim().toLowerCase(), trimmedCode);
      onActivated();
    } catch (err) {
      setError(humanizeActivationError(err));
      setSubmitting(false);
    }
  }

  function humanizeActivationError(err: unknown): string {
    const raw = err instanceof Error ? err.message : String(err);
    // Backend collapses unknown_code / wrong_email / expired into a
    // single 401 / invalid_activation. Surface a generic message so
    // we don't leak which field was wrong.
    if (raw.includes("too_many_attempts")) {
      return "Too many attempts on this code. Ask the admin for a new invite.";
    }
    if (raw.includes("invalid_activation")) {
      return "Couldn't verify that email + code combination. Double-check the code in your invite email, then try again.";
    }
    // Backend Zod validation rejection: the body has shape
    // { error: { issues: [{ message, path }, ...], name: "ZodError" } }.
    // Pull out the first issue message — much friendlier than the raw JSON.
    const zodMatch = raw.match(/\{[^]*?"name":"ZodError"[^]*?\}/);
    if (zodMatch) {
      try {
        const start = raw.indexOf("{", raw.indexOf("error"));
        const parsed = start >= 0 ? JSON.parse(raw.slice(start)) : null;
        const firstIssue = parsed?.error?.issues?.[0];
        const path = Array.isArray(firstIssue?.path) ? firstIssue.path.join(".") : "";
        const message = firstIssue?.message;
        if (message) {
          return path
            ? `${capitalize(String(path))}: ${String(message).toLowerCase()}.`
            : String(message);
        }
      } catch {
        /* fall through to generic */
      }
    }
    if (raw.includes("400")) {
      return "The activation code or email looks wrong — please double-check both and try again.";
    }
    if (raw.toLowerCase().includes("network") || raw.includes("ECONNREFUSED")) {
      return "Couldn't reach the activation server. Check your connection and try again.";
    }
    return "Activation failed. Try again, or contact the admin if it keeps happening.";
  }

  function capitalize(s: string): string {
    return s.length === 0 ? s : s[0]!.toUpperCase() + s.slice(1);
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
            This copy of Nugget connects to a shared server. Enter the email and
            activation code its admin gave you.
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

        </form>
      </motion.div>
    </div>
  );
}
