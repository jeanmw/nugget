import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { motion } from "framer-motion";
import {
  createPlannedSession,
  getSettings,
  listPlannedSessions,
  startRecordingFromPlan,
  suggestCallPlan,
  updatePlannedSession,
} from "@/lib/ipc";
import Button from "@/components/Button";

function defaultSessionTitle(): string {
  try {
    return new Intl.DateTimeFormat(undefined, {
      month: "short",
      day: "numeric",
      year: "numeric",
      hour: "numeric",
      minute: "2-digit",
    }).format(new Date());
  } catch {
    return new Date().toLocaleString();
  }
}

function parseDurationMinutes(raw: string): number | null {
  const n = Number.parseInt(raw.trim(), 10);
  if (!Number.isFinite(n) || n <= 0 || n > 240) return null;
  return n;
}

export default function Plan(): JSX.Element {
  const navigate = useNavigate();
  const { id: editId } = useParams<{ id?: string }>();
  const isEditMode = Boolean(editId);

  const [title, setTitle] = useState(defaultSessionTitle());
  const [questions, setQuestions] = useState<string[]>([""]);
  const [durationStr, setDurationStr] = useState("");
  const [prospectContext, setProspectContext] = useState("");
  const [contextExpanded, setContextExpanded] = useState(false);

  const [saving, setSaving] = useState(false);
  const [starting, setStarting] = useState(false);
  const [suggesting, setSuggesting] = useState(false);
  const [suggestError, setSuggestError] = useState<string | null>(null);
  const [founderContextIsSet, setFounderContextIsSet] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const titleRef = useRef<HTMLInputElement | null>(null);

  // Load settings to know if Auto-suggest should be enabled
  useEffect(() => {
    getSettings()
      .then((raw) => {
        const ctx = (
          raw as { founder?: { what_youre_working_on?: string | null } }
        ).founder?.what_youre_working_on;
        setFounderContextIsSet(Boolean(ctx && ctx.trim().length > 0));
      })
      .catch(() => {});
  }, []);

  // In edit mode: load the existing planned session
  useEffect(() => {
    if (!editId) {
      titleRef.current?.focus();
      return;
    }
    listPlannedSessions()
      .then((sessions) => {
        const session = sessions.find((s) => s.id === editId);
        if (!session) {
          setLoadError("Plan not found — it may have already started recording.");
          return;
        }
        setTitle(session.title);
        setQuestions(
          session.callPlan.length > 0 ? session.callPlan : [""],
        );
        if (session.plannedDurationSec && session.plannedDurationSec > 0) {
          setDurationStr(String(Math.round(session.plannedDurationSec / 60)));
        }
        if (session.prospectContext) {
          setProspectContext(session.prospectContext);
          setContextExpanded(true);
        }
      })
      .catch((e) => {
        setLoadError(String(e));
      });
  }, [editId]);

  function addRow(): void {
    if (questions.length >= 12) return;
    setQuestions((prev) => [...prev, ""]);
  }

  function updateRow(idx: number, value: string): void {
    setQuestions((prev) => prev.map((q, i) => (i === idx ? value : q)));
  }

  function deleteRow(idx: number): void {
    const next = questions.filter((_, i) => i !== idx);
    setQuestions(next.length > 0 ? next : [""]);
  }

  function clearAll(): void {
    setQuestions([""]);
  }

  async function handleAutoSuggest(): Promise<void> {
    if (!founderContextIsSet || suggesting) return;
    setSuggesting(true);
    setSuggestError(null);
    try {
      const draft = await suggestCallPlan();
      if (draft.length > 0) {
        setQuestions(draft);
      } else {
        setSuggestError("Got an empty draft back — try again.");
      }
    } catch (e) {
      setSuggestError(String(e));
    } finally {
      setSuggesting(false);
    }
  }

  function collectPayload(): {
    title: string;
    callPlan: string[];
    plannedDurationSec: number | undefined;
    prospectContext: string | undefined;
  } {
    const cleanPlan = questions
      .map((q) => q.trim())
      .filter((q) => q.length > 0);
    const durationMin = parseDurationMinutes(durationStr);
    const ctx = prospectContext.trim() || undefined;
    return {
      title: title.trim() || defaultSessionTitle(),
      callPlan: cleanPlan,
      plannedDurationSec: durationMin != null ? durationMin * 60 : undefined,
      prospectContext: ctx,
    };
  }

  const handleSavePlan = useCallback(async (): Promise<void> => {
    setSaving(true);
    const payload = collectPayload();
    try {
      if (isEditMode && editId) {
        await updatePlannedSession({
          id: editId,
          ...payload,
          callPlan: payload.callPlan.length > 0 ? payload.callPlan : undefined,
        });
      } else {
        await createPlannedSession({
          ...payload,
          callPlan: payload.callPlan.length > 0 ? payload.callPlan : undefined,
        });
      }
      navigate("/");
    } catch (e) {
      console.error("Failed to save plan:", e);
    } finally {
      setSaving(false);
    }
  }, [editId, isEditMode, navigate, title, questions, durationStr, prospectContext]);

  const handleSaveAndStart = useCallback(async (): Promise<void> => {
    setStarting(true);
    const payload = collectPayload();
    try {
      let sessionId: string;
      if (isEditMode && editId) {
        await updatePlannedSession({
          id: editId,
          ...payload,
          callPlan: payload.callPlan.length > 0 ? payload.callPlan : undefined,
        });
        sessionId = await startRecordingFromPlan(editId);
      } else {
        sessionId = await createPlannedSession({
          ...payload,
          callPlan: payload.callPlan.length > 0 ? payload.callPlan : undefined,
        });
        sessionId = await startRecordingFromPlan(sessionId);
      }
      navigate(`/session/live?sid=${encodeURIComponent(sessionId)}`);
    } catch (e) {
      console.error("Failed to save and start:", e);
      setStarting(false);
    }
  }, [editId, isEditMode, navigate, title, questions, durationStr, prospectContext]);

  if (loadError) {
    return (
      <div className="flex min-h-screen flex-col items-center justify-center bg-surface-0 px-8">
        <p className="text-sm text-signal-error">{loadError}</p>
        <button
          type="button"
          onClick={() => navigate("/")}
          className="mt-4 text-xs text-text-faint hover:text-text-muted"
        >
          ← Back to home
        </button>
      </div>
    );
  }

  return (
    <div className="flex min-h-screen flex-col items-center bg-surface-0 px-8 pt-12 pb-24">
      <motion.div
        initial={{ opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.3, ease: [0.2, 0.8, 0.2, 1] }}
        className="w-full max-w-lg"
      >
        <h1 className="font-serif text-3xl leading-tight text-text-primary">
          Plan your call
        </h1>
        <p className="mt-2 text-sm leading-relaxed text-text-muted">
          Build your agenda now. Start recording when you're ready — could be
          later, could be right now.
        </p>

        {/* Title */}
        <div className="mt-8">
          <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
            Title
          </label>
          <input
            ref={titleRef}
            type="text"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            maxLength={200}
            className="mt-1 w-full rounded-md border border-border-subtle bg-surface-1 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
          />
        </div>

        {/* Agenda */}
        <div className="mt-6">
          <div className="flex items-baseline justify-between">
            <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
              Agenda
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
                  placeholder="What do you want to learn from this call?"
                  maxLength={300}
                  className="flex-1 rounded-md border border-border-subtle bg-surface-1 px-3 py-1.5 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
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

        {/* Expected duration */}
        <div className="mt-6">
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
              className="w-20 rounded-md border border-border-subtle bg-surface-1 px-3 py-1.5 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
            />
            <span className="text-xs text-text-faint">minutes</span>
          </div>
        </div>

        {/* Prospect context — collapsed by default */}
        <div className="mt-6">
          <button
            type="button"
            onClick={() => setContextExpanded((v) => !v)}
            className="flex items-center gap-2 text-[10px] uppercase tracking-[0.14em] text-text-faint hover:text-text-muted"
          >
            <svg
              xmlns="http://www.w3.org/2000/svg"
              viewBox="0 0 16 16"
              fill="currentColor"
              className={`h-3 w-3 transition-transform ${contextExpanded ? "rotate-90" : ""}`}
            >
              <path
                fillRule="evenodd"
                d="M6.22 4.22a.75.75 0 0 1 1.06 0l3.25 3.25a.75.75 0 0 1 0 1.06l-3.25 3.25a.75.75 0 0 1-1.06-1.06L8.94 8 6.22 5.28a.75.75 0 0 1 0-1.06Z"
                clipRule="evenodd"
              />
            </svg>
            Who are you talking to? (optional)
          </button>

          {contextExpanded && (
            <motion.div
              initial={{ opacity: 0, height: 0 }}
              animate={{ opacity: 1, height: "auto" }}
              exit={{ opacity: 0, height: 0 }}
              transition={{ duration: 0.15 }}
            >
              <textarea
                value={prospectContext}
                onChange={(e) => setProspectContext(e.target.value)}
                placeholder="Role, company, what they care about, anything you know…"
                rows={4}
                className="mt-2 w-full resize-none rounded-md border border-border-subtle bg-surface-1 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
              />
              <p className="mt-1 text-[11px] leading-relaxed text-text-faint">
                Discovery uses this to tailor the coaching during the call.
              </p>
            </motion.div>
          )}
        </div>

        {/* Action row */}
        <div className="mt-10 flex items-center gap-3">
          <Button
            size="md"
            variant="primary"
            disabled={starting || saving}
            onClick={() => void handleSaveAndStart()}
          >
            {starting ? "Starting…" : "Save & start recording"}
          </Button>
          <Button
            size="md"
            variant="secondary"
            disabled={saving || starting}
            onClick={() => void handleSavePlan()}
          >
            {saving ? "Saving…" : "Save plan"}
          </Button>
          <button
            type="button"
            onClick={() => navigate("/")}
            className="text-sm text-text-faint transition-colors hover:text-text-muted"
          >
            Cancel
          </button>
        </div>
      </motion.div>
    </div>
  );
}
