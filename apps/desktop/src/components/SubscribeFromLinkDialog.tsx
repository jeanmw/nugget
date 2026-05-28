import { useState } from "react";
import { motion, AnimatePresence } from "framer-motion";
import Button from "@/components/Button";
import { previewSharedMode, subscribeToSharedMode } from "@/lib/ipc";
import type { CustomMode, SharedModePreview } from "@/lib/types";

interface SubscribeFromLinkDialogProps {
  open: boolean;
  onClose: () => void;
  onSubscribed: (mode: CustomMode) => void;
}

/** Accept either a bare token or a `<app-base-url>/m/<token>` link.
 *  Anything trailing the token (query string, fragment) is stripped. */
function extractToken(input: string): string {
  const trimmed = input.trim();
  if (!trimmed) return "";
  // Strip protocol + host + path prefix down to the segment after `/m/`.
  const slashM = trimmed.lastIndexOf("/m/");
  const after = slashM >= 0 ? trimmed.slice(slashM + 3) : trimmed;
  // Drop a trailing slash, query string, or fragment.
  return after.split(/[?#/]/)[0] ?? "";
}

export default function SubscribeFromLinkDialog({
  open,
  onClose,
  onSubscribed,
}: SubscribeFromLinkDialogProps): JSX.Element {
  const [raw, setRaw] = useState("");
  const [preview, setPreview] = useState<SharedModePreview | null>(null);
  const [token, setToken] = useState<string | null>(null);
  const [loadingPreview, setLoadingPreview] = useState(false);
  const [subscribing, setSubscribing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  function reset(): void {
    setRaw("");
    setPreview(null);
    setToken(null);
    setError(null);
    setLoadingPreview(false);
    setSubscribing(false);
  }

  function handleClose(): void {
    reset();
    onClose();
  }

  async function handlePreview(): Promise<void> {
    const t = extractToken(raw);
    if (!t) {
      setError("Paste a share link or token.");
      return;
    }
    setError(null);
    setPreview(null);
    setToken(t);
    setLoadingPreview(true);
    try {
      const p = await previewSharedMode(t);
      setPreview(p);
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(
        msg.includes("410") || msg.toLowerCase().includes("revoked")
          ? "This share link has been revoked or the mode was deleted."
          : `Couldn't load preview: ${msg}`,
      );
    } finally {
      setLoadingPreview(false);
    }
  }

  async function handleSubscribe(): Promise<void> {
    if (!token) return;
    setError(null);
    setSubscribing(true);
    try {
      const saved = await subscribeToSharedMode(token);
      onSubscribed(saved);
      reset();
    } catch (e) {
      setError(
        `Couldn't subscribe: ${e instanceof Error ? e.message : String(e)}`,
      );
    } finally {
      setSubscribing(false);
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
          onClick={handleClose}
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
            aria-label="Subscribe to shared mode"
          >
            <div className="px-6 py-5">
              <h2 className="font-serif text-xl text-text-primary">
                Subscribe from link
              </h2>
              <p className="mt-1 text-xs text-text-faint">
                Paste a share link or token from someone who's already
                made a custom mode. You'll see a preview before
                subscribing. Subscribed modes stay synced with the
                author's updates.
              </p>

              <div className="mt-4">
                <label className="text-[10px] uppercase tracking-wider text-text-faint">
                  Share link or token
                </label>
                <div className="mt-1 flex gap-2">
                  <input
                    type="text"
                    value={raw}
                    onChange={(e) => {
                      setRaw(e.target.value);
                      if (error) setError(null);
                      if (preview) {
                        setPreview(null);
                        setToken(null);
                      }
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        void handlePreview();
                      }
                    }}
                    placeholder="https://… or token"
                    className="flex-1 rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                  />
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => void handlePreview()}
                    disabled={loadingPreview || subscribing || !raw.trim()}
                  >
                    {loadingPreview ? "Loading…" : "Preview"}
                  </Button>
                </div>
              </div>

              {error && (
                <div className="mt-3 rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-xs text-red-300">
                  {error}
                </div>
              )}

              {preview && (
                <div className="mt-4 rounded-lg border border-border-subtle bg-surface-0 px-4 py-3">
                  <div className="text-[10px] uppercase tracking-wider text-text-faint">
                    Preview
                  </div>
                  <div className="mt-2 flex items-start gap-3">
                    <span
                      className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md text-lg"
                      style={{
                        backgroundColor: `${preview.accent_color}22`,
                      }}
                    >
                      {preview.emoji}
                    </span>
                    <div className="min-w-0">
                      <div className="text-sm font-medium text-text-primary">
                        {preview.label}
                      </div>
                      <div className="text-xs text-text-faint">
                        {preview.persona}
                      </div>
                      <div className="mt-1 text-xs text-text-muted">
                        {preview.one_liner}
                      </div>
                      <div className="mt-1.5 text-[10px] uppercase tracking-wider text-text-faint">
                        {preview.rule_count}{" "}
                        {preview.rule_count === 1 ? "rule" : "rules"}
                      </div>
                    </div>
                  </div>

                  {preview.ingested_url_summaries.length > 0 && (
                    <div className="mt-3 border-t border-border-subtle pt-3">
                      <div className="text-[10px] uppercase tracking-wider text-text-faint">
                        Reference material
                      </div>
                      <ul className="mt-1.5 space-y-1.5">
                        {preview.ingested_url_summaries.map((u) => (
                          <li
                            key={u.url}
                            className="text-[11px] text-text-muted"
                          >
                            <div className="truncate text-text-primary">
                              {u.title || u.url}
                            </div>
                            <div className="line-clamp-2 text-text-faint">
                              {u.summary}
                            </div>
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}

                  {preview.shared_triggers.length > 0 && (
                    <div className="mt-3 flex flex-wrap items-center gap-1.5">
                      <span className="text-[10px] uppercase tracking-wider text-text-faint">
                        Shared triggers:
                      </span>
                      {preview.shared_triggers.map((t) => (
                        <span
                          key={t}
                          className="rounded-full border border-border-subtle px-2 py-0.5 text-[10px] text-text-faint"
                        >
                          {t}
                        </span>
                      ))}
                    </div>
                  )}
                </div>
              )}

              <div className="mt-5 flex items-center justify-end gap-2">
                <Button size="sm" variant="ghost" onClick={handleClose}>
                  Cancel
                </Button>
                <Button
                  size="sm"
                  onClick={() => void handleSubscribe()}
                  disabled={!preview || !token || subscribing}
                >
                  {subscribing ? "Subscribing…" : "Subscribe"}
                </Button>
              </div>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
