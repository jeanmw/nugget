import { useEffect, useRef, useState } from "react";
import { motion, AnimatePresence } from "framer-motion";
import { suggestCallPlan } from "@/lib/ipc";
import Button from "@/components/Button";

export interface PreCallResult {
  title: string;
  callPlan: string[];
  plannedDurationSec: number | null;
}

interface PreCallDialogProps {
  open: boolean;
  defaultTitle: string;
  /** When the founder context in Settings is empty, the Auto-suggest
   *  button is disabled and a hint points the user to Settings. */
  founderContextIsSet: boolean;
  onStart: (result: PreCallResult) => void;
  onCancel: () => void;
}

function parseDurationMinutes(raw: string): number | null {
  const n = Number.parseInt(raw.trim(), 10);
  if (!Number.isFinite(n)) return null;
  if (n <= 0) return null;
  if (n > 240) return null;
  return n;
}

/** Pre-call dialog shown when the founder clicks "Start session" on
 *  Home or the meeting-detected toast. Lets them set a question
 *  checklist + optional expected duration, or skip both. Nothing is
 *  persisted until "Start session" is clicked. */
export default function PreCallDialog({
  open,
  defaultTitle,
  founderContextIsSet,
  onStart,
  onCancel,
}: PreCallDialogProps): JSX.Element | null {
  const [title, setTitle] = useState(defaultTitle);
  const [questions, setQuestions] = useState<string[]>([""]);
  const [durationStr, setDurationStr] = useState("");
  const [suggesting, setSuggesting] = useState(false);
  const [suggestError, setSuggestError] = useState<string | null>(null);
  const firstInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (open) {
      setTitle(defaultTitle);
      setQuestions([""]);
      setDurationStr("");
      setSuggestError(null);
      // Focus the title input on open so keyboard users can start typing.
      requestAnimationFrame(() => firstInputRef.current?.focus());
    }
  }, [open, defaultTitle]);

  function addRow(): void {
    if (questions.length >= 12) return;
    setQuestions((prev) => [...prev, ""]);
  }

  function updateRow(idx: number, value: string): void {
    setQuestions((prev) => prev.map((q, i) => (i === idx ? value : q)));
  }

  function deleteRow(idx: number): void {
    setQuestions((prev) => prev.filter((_, i) => i !== idx));
  }

  function clearAll(): void {
    setQuestions([""]);
  }

  async function handleAutoSuggest(): Promise<void> {
    if (!founderContextIsSet || suggesting) return;
    setSuggesting(true);
    setSuggestError(null);
    try {
      const result = await suggestCallPlan("", "");
      if (result.insufficientContext) {
        setSuggestError(result.message ?? "Add prospect context on the /plan page for better suggestions.");
      } else if (result.questions.length > 0) {
        setQuestions(result.questions);
      } else {
        setSuggestError("Got an empty draft back — try again.");
      }
    } catch (e) {
      setSuggestError(String(e));
    } finally {
      setSuggesting(false);
    }
  }

  function startWith(plan: string[]): void {
    const durationMin = parseDurationMinutes(durationStr);
    onStart({
      title: title.trim() || defaultTitle,
      callPlan: plan,
      plannedDurationSec: durationMin == null ? null : durationMin * 60,
    });
  }

  function handleStart(): void {
    const cleanPlan = questions
      .map((q) => q.trim())
      .filter((q) => q.length > 0);
    startWith(cleanPlan);
  }

  function handleSkipAndStart(): void {
    startWith([]);
  }

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.15 }}
          className="fixed inset-0 z-[60] flex items-center justify-center bg-black/60 backdrop-blur-sm p-4"
          onClick={onCancel}
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.97, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.98, y: 4 }}
            transition={{ type: "spring", stiffness: 380, damping: 32 }}
            className="w-full max-w-lg rounded-2xl border border-border-subtle bg-surface-1 shadow-2xl shadow-black/40"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="px-6 py-5">
              <h2 className="font-serif text-xl text-text-primary">
                Start a session
              </h2>
              <p className="mt-1 text-xs text-text-faint">
                Optional plan + duration. Both help the coach tailor its
                nudges — skip either if you just want to record.
              </p>

              <div className="mt-5">
                <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                  Title
                </label>
                <input
                  ref={firstInputRef}
                  type="text"
                  value={title}
                  onChange={(e) => setTitle(e.target.value)}
                  maxLength={200}
                  className="mt-1 w-full rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                />
              </div>

              <div className="mt-5">
                <div className="flex items-baseline justify-between">
                  <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                    Questions to cover
                  </label>
                  <div className="flex items-center gap-3">
                    {!founderContextIsSet && (
                      <span className="text-[10px] text-text-faint">
                        Fill Settings → Founder context to auto-suggest
                      </span>
                    )}
                    <button
                      type="button"
                      onClick={() => void handleAutoSuggest()}
                      disabled={!founderContextIsSet || suggesting}
                      className="text-[11px] font-medium text-accent transition-opacity hover:opacity-80 disabled:cursor-not-allowed disabled:opacity-40"
                    >
                      {suggesting ? "Drafting…" : "Auto-suggest"}
                    </button>
                  </div>
                </div>
                <div className="mt-2 space-y-1.5">
                  {questions.map((q, idx) => (
                    <div key={idx} className="flex items-center gap-2">
                      <span className="w-5 flex-shrink-0 text-right text-xs text-text-faint">
                        {idx + 1}.
                      </span>
                      <input
                        type="text"
                        value={q}
                        onChange={(e) => updateRow(idx, e.target.value)}
                        placeholder="e.g. Walk me through the last time you had to do X manually."
                        maxLength={300}
                        className="flex-1 rounded-md border border-border-subtle bg-surface-0 px-3 py-1.5 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                      />
                      <button
                        type="button"
                        onClick={() => deleteRow(idx)}
                        className="text-text-faint transition-colors hover:text-signal-error"
                        title="Remove"
                        aria-label="Remove question"
                      >
                        &#x2715;
                      </button>
                    </div>
                  ))}
                </div>
                <div className="mt-2 flex items-center gap-4">
                  <button
                    type="button"
                    onClick={addRow}
                    disabled={questions.length >= 12}
                    className="text-[11px] text-text-muted hover:text-text-primary disabled:opacity-40"
                  >
                    + Add another
                  </button>
                  {questions.some((q) => q.trim().length > 0) && (
                    <button
                      type="button"
                      onClick={clearAll}
                      className="text-[11px] text-text-faint hover:text-text-muted"
                    >
                      Clear all
                    </button>
                  )}
                  {suggestError && (
                    <span className="text-[11px] text-signal-error">
                      {suggestError}
                    </span>
                  )}
                </div>
              </div>

              <div className="mt-5">
                <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                  Expected duration (optional)
                </label>
                <div className="mt-1 flex items-center gap-2">
                  <input
                    type="number"
                    inputMode="numeric"
                    min={1}
                    max={240}
                    value={durationStr}
                    onChange={(e) => setDurationStr(e.target.value)}
                    placeholder="e.g. 30"
                    className="w-20 rounded-md border border-border-subtle bg-surface-0 px-3 py-1.5 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                  />
                  <span className="text-xs text-text-faint">minutes</span>
                </div>
              </div>
            </div>

            <div className="flex items-center justify-end gap-2 border-t border-border-subtle px-6 py-4">
              <button
                type="button"
                onClick={onCancel}
                className="text-xs text-text-faint transition-colors hover:text-text-muted"
              >
                Cancel
              </button>
              <Button
                size="sm"
                variant="ghost"
                onClick={handleSkipAndStart}
              >
                Skip &amp; start
              </Button>
              <Button size="sm" variant="primary" onClick={handleStart}>
                Start session
              </Button>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
