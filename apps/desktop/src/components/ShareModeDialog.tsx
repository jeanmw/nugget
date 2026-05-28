import { useEffect, useMemo, useState } from "react";
import { motion, AnimatePresence } from "framer-motion";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import Button from "@/components/Button";
import {
  getCustomMode,
  revokeCustomModeShare,
  shareCustomMode,
} from "@/lib/ipc";
import type { CustomMode } from "@/lib/types";

interface ShareModeDialogProps {
  open: boolean;
  mode: CustomMode;
  onClose: () => void;
  /** Called when the share state changes so the parent can refresh its
   *  list (in case status badges depend on it later). */
  onChanged?: () => void;
}

const EMAIL_RE = /\S+@\S+\.\S+/g;
const PHONE_RE = /(\+?\d[\d\s().-]{7,})/g;

/** Sniff PII out of the mode's free-form description + the strings
 *  inside its compiled rulebook. Used to non-blockingly warn authors
 *  before they mint a public share link. */
function findPii(mode: CustomMode): string[] {
  const haystack = [
    mode.source.free_form_description,
    ...mode.coach_rules.map((r) => r.name),
    ...mode.coach_rules.map((r) => r.trigger),
    ...mode.coach_rules.map((r) => r.nudge_action),
    ...mode.coach_rules.flatMap((r) =>
      r.examples.flatMap((ex) => [ex.utterance, ex.why_flagged]),
    ),
  ].join("\n");
  const hits = new Set<string>();
  for (const m of haystack.matchAll(EMAIL_RE)) hits.add(m[0]);
  for (const m of haystack.matchAll(PHONE_RE)) {
    const trimmed = m[0].trim();
    // Filter out the obvious year-only false positives (8-digit ids
    // without separators are usually not phone numbers in this context).
    if (/\D/.test(trimmed)) hits.add(trimmed);
  }
  return Array.from(hits);
}

export default function ShareModeDialog({
  open,
  mode,
  onClose,
  onChanged,
}: ShareModeDialogProps): JSX.Element {
  const [shareUrl, setShareUrl] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [minting, setMinting] = useState(false);
  const [revoking, setRevoking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const piiHits = useMemo(() => findPii(mode), [mode]);

  // When the dialog opens, refetch the mode to discover whether it's
  // already shared (the backend tracks share state but the list payload
  // doesn't currently surface it).
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setShareUrl(null);
    setError(null);
    setCopied(false);
    setLoading(true);
    // We don't have a "is this shared?" endpoint without minting; the
    // simplest correct behavior is to leave it un-minted on dialog
    // open and let the user explicitly mint. Idempotency on the
    // backend means re-clicking is safe.
    (async () => {
      try {
        // Touch the mode to make sure it still exists; ignore the body.
        await getCustomMode(mode.id);
      } catch (e) {
        if (!cancelled)
          setError(
            `Couldn't load mode: ${e instanceof Error ? e.message : String(e)}`,
          );
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [open, mode.id]);

  async function handleMint(): Promise<void> {
    setError(null);
    setMinting(true);
    try {
      const info = await shareCustomMode(mode.id);
      setShareUrl(info.share_url);
      onChanged?.();
    } catch (e) {
      setError(
        `Couldn't create share link: ${e instanceof Error ? e.message : String(e)}`,
      );
    } finally {
      setMinting(false);
    }
  }

  async function handleRevoke(): Promise<void> {
    if (
      !window.confirm(
        "Revoke this share link? Anyone who hasn't already subscribed loses access. Existing subscribers keep their copy but will see it as no-longer-maintained.",
      )
    ) {
      return;
    }
    setError(null);
    setRevoking(true);
    try {
      await revokeCustomModeShare(mode.id);
      setShareUrl(null);
      onChanged?.();
    } catch (e) {
      setError(
        `Revoke failed: ${e instanceof Error ? e.message : String(e)}`,
      );
    } finally {
      setRevoking(false);
    }
  }

  async function handleCopy(): Promise<void> {
    if (!shareUrl) return;
    try {
      await writeText(shareUrl);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch (e) {
      setError(`Copy failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.15 }}
          className="fixed inset-0 z-[60] flex items-center justify-center bg-black/60 p-4 backdrop-blur-sm"
          onClick={onClose}
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.97, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.98, y: 4 }}
            transition={{ type: "spring", stiffness: 380, damping: 32 }}
            className="w-full max-w-lg rounded-2xl border border-border-subtle bg-surface-1 shadow-2xl shadow-black/40"
            onClick={(e) => e.stopPropagation()}
            role="dialog"
            aria-modal="true"
            aria-label="Share custom mode"
          >
            <div className="px-6 py-5">
              <h2 className="font-serif text-xl text-text-primary">
                Share &ldquo;{mode.label}&rdquo;
              </h2>
              <p className="mt-1 text-xs text-text-faint">
                Anyone with the link can subscribe. They'll see your label,
                persona, one-liner, and rule count before deciding — the
                rules themselves only travel after they subscribe. You can
                revoke at any time.
              </p>

              <div className="mt-4 rounded-lg border border-border-subtle bg-surface-0 px-4 py-3">
                <div className="text-[10px] uppercase tracking-wider text-text-faint">
                  Preview a recipient will see
                </div>
                <div className="mt-2 flex items-start gap-3">
                  <span
                    className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md text-lg"
                    style={{ backgroundColor: `${mode.accent_color}22` }}
                  >
                    {mode.emoji}
                  </span>
                  <div className="min-w-0">
                    <div className="text-sm font-medium text-text-primary">
                      {mode.label}
                    </div>
                    <div className="text-xs text-text-faint">
                      {mode.persona}
                    </div>
                    <div className="mt-1 text-xs text-text-muted">
                      {mode.one_liner}
                    </div>
                    <div className="mt-1.5 text-[10px] uppercase tracking-wider text-text-faint">
                      {mode.coach_rules.length}{" "}
                      {mode.coach_rules.length === 1 ? "rule" : "rules"}
                    </div>
                  </div>
                </div>
              </div>

              {piiHits.length > 0 && (
                <div className="mt-3 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs text-amber-200">
                  <div className="font-medium">
                    Possible personal info detected
                  </div>
                  <div className="mt-1 text-[11px] text-amber-200/80">
                    Recipients who subscribe will receive the full rulebook,
                    which appears to contain:
                  </div>
                  <ul className="mt-1 list-disc pl-5 text-[11px] text-amber-200/80">
                    {piiHits.slice(0, 5).map((h) => (
                      <li key={h} className="break-all">
                        {h}
                      </li>
                    ))}
                    {piiHits.length > 5 && (
                      <li>+ {piiHits.length - 5} more</li>
                    )}
                  </ul>
                </div>
              )}

              {error && (
                <div className="mt-3 rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-xs text-red-300">
                  {error}
                </div>
              )}

              {shareUrl && (
                <div className="mt-4">
                  <label className="text-[10px] uppercase tracking-wider text-text-faint">
                    Share link
                  </label>
                  <div className="mt-1 flex items-center gap-2">
                    <input
                      type="text"
                      value={shareUrl}
                      readOnly
                      onFocus={(e) => e.currentTarget.select()}
                      className="flex-1 rounded-md border border-border-subtle bg-surface-0 px-3 py-2 font-mono text-xs text-text-primary focus:border-accent focus:outline-none"
                    />
                    <Button
                      size="sm"
                      variant={copied ? "primary" : "outline"}
                      onClick={() => void handleCopy()}
                    >
                      {copied ? "Copied" : "Copy"}
                    </Button>
                  </div>
                </div>
              )}

              <div className="mt-5 flex flex-wrap items-center justify-end gap-2">
                <Button size="sm" variant="ghost" onClick={onClose}>
                  Close
                </Button>
                {shareUrl ? (
                  <Button
                    size="sm"
                    variant="danger"
                    onClick={() => void handleRevoke()}
                    disabled={revoking}
                  >
                    {revoking ? "Revoking…" : "Revoke link"}
                  </Button>
                ) : (
                  <Button
                    size="sm"
                    onClick={() => void handleMint()}
                    disabled={minting || loading}
                  >
                    {minting ? "Creating…" : "Create share link"}
                  </Button>
                )}
              </div>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
