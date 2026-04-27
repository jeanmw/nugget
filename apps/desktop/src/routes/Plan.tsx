import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { motion } from "framer-motion";
import {
  attachFileToSession,
  attachUrlToSession,
  createPlannedSession,
  getSettings,
  listAttachments,
  listPlannedSessions,
  removeAttachment,
  startRecordingFromPlan,
  suggestCallPlan,
  updatePlannedSession,
} from "@/lib/ipc";
import type { AttachmentRow } from "@/lib/types";
import Button from "@/components/Button";
import ContextSection, { type PendingFile } from "@/components/ContextSection";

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

  // Prospect context
  const [prospectNotes, setProspectNotes] = useState("");
  const [prospectExpanded, setProspectExpanded] = useState(false);
  const [prospectSaved, setProspectSaved] = useState<AttachmentRow[]>([]);
  const [prospectPendingFiles, setProspectPendingFiles] = useState<PendingFile[]>([]);
  const [prospectPendingUrls, setProspectPendingUrls] = useState<string[]>([]);

  // Call context
  const [callNotes, setCallNotes] = useState("");
  const [callExpanded, setCallExpanded] = useState(false);
  const [callSaved, setCallSaved] = useState<AttachmentRow[]>([]);
  const [callPendingFiles, setCallPendingFiles] = useState<PendingFile[]>([]);
  const [callPendingUrls, setCallPendingUrls] = useState<string[]>([]);

  const [saving, setSaving] = useState(false);
  const [starting, setStarting] = useState(false);
  const [suggesting, setSuggesting] = useState(false);
  const [suggestError, setSuggestError] = useState<string | null>(null);
  const [founderContextIsSet, setFounderContextIsSet] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const titleRef = useRef<HTMLInputElement | null>(null);
  const questionRefs = useRef<Map<number, HTMLInputElement>>(new Map());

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

  // Edit mode: load existing planned session and its attachments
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
        setQuestions(session.callPlan.length > 0 ? session.callPlan : [""]);
        if (session.plannedDurationSec && session.plannedDurationSec > 0) {
          setDurationStr(String(Math.round(session.plannedDurationSec / 60)));
        }
        if (session.prospectContext) {
          setProspectNotes(session.prospectContext);
          setProspectExpanded(true);
        }
        if (session.callContext) {
          setCallNotes(session.callContext);
          setCallExpanded(true);
        }
      })
      .catch((e) => setLoadError(String(e)));

    // Load saved attachments for both buckets
    Promise.all([
      listAttachments(editId, "prospect"),
      listAttachments(editId, "call"),
    ])
      .then(([p, c]) => {
        if (p.length > 0) {
          setProspectSaved(p);
          setProspectExpanded(true);
        }
        if (c.length > 0) {
          setCallSaved(c);
          setCallExpanded(true);
        }
      })
      .catch(() => {});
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
    callContext: string | undefined;
  } {
    const cleanPlan = questions
      .map((q) => q.trim())
      .filter((q) => q.length > 0);
    const durationMin = parseDurationMinutes(durationStr);
    return {
      title: title.trim() || defaultSessionTitle(),
      callPlan: cleanPlan,
      plannedDurationSec: durationMin != null ? durationMin * 60 : undefined,
      prospectContext: prospectNotes.trim() || undefined,
      callContext: callNotes.trim() || undefined,
    };
  }

  /** Flush pending attachments to an already-created session. */
  async function flushPendingAttachments(sessionId: string): Promise<void> {
    await Promise.all([
      ...prospectPendingFiles.map((f) =>
        attachFileToSession(sessionId, "prospect", f.path),
      ),
      ...prospectPendingUrls.map((u) =>
        attachUrlToSession(sessionId, "prospect", u),
      ),
      ...callPendingFiles.map((f) =>
        attachFileToSession(sessionId, "call", f.path),
      ),
      ...callPendingUrls.map((u) =>
        attachUrlToSession(sessionId, "call", u),
      ),
    ]);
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
        await flushPendingAttachments(editId);
      } else {
        const newId = await createPlannedSession({
          ...payload,
          callPlan: payload.callPlan.length > 0 ? payload.callPlan : undefined,
        });
        await flushPendingAttachments(newId);
      }
      navigate("/");
    } catch (e) {
      console.error("Failed to save plan:", e);
    } finally {
      setSaving(false);
    }
  }, [editId, isEditMode, navigate, title, questions, durationStr, prospectNotes, callNotes, prospectPendingFiles, prospectPendingUrls, callPendingFiles, callPendingUrls]);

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
        await flushPendingAttachments(editId);
        sessionId = await startRecordingFromPlan(editId);
      } else {
        sessionId = await createPlannedSession({
          ...payload,
          callPlan: payload.callPlan.length > 0 ? payload.callPlan : undefined,
        });
        await flushPendingAttachments(sessionId);
        sessionId = await startRecordingFromPlan(sessionId);
      }
      navigate(`/session/live?sid=${encodeURIComponent(sessionId)}`);
    } catch (e) {
      console.error("Failed to save and start:", e);
      setStarting(false);
    }
  }, [editId, isEditMode, navigate, title, questions, durationStr, prospectNotes, callNotes, prospectPendingFiles, prospectPendingUrls, callPendingFiles, callPendingUrls]);

  // Edit-mode: remove a saved attachment immediately via IPC
  async function handleRemoveSavedProspect(id: number): Promise<void> {
    await removeAttachment(id);
    setProspectSaved((prev) => prev.filter((a) => a.id !== id));
  }

  async function handleRemoveSavedCall(id: number): Promise<void> {
    await removeAttachment(id);
    setCallSaved((prev) => prev.filter((a) => a.id !== id));
  }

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
                  ref={(el) => {
                    if (el) questionRefs.current.set(idx, el);
                    else questionRefs.current.delete(idx);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.shiftKey) {
                      e.preventDefault();
                      if (q.trim().length > 0 && questions.length < 12) {
                        const newIdx = questions.length;
                        addRow();
                        requestAnimationFrame(() => {
                          questionRefs.current.get(newIdx)?.focus();
                        });
                      }
                    }
                  }}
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

        {/* Prospect context */}
        <ContextSection
          label="Prospect context"
          notesPlaceholder="Role, company, what they care about, anything you know…"
          notes={prospectNotes}
          onNotesChange={setProspectNotes}
          savedAttachments={prospectSaved}
          onRemoveSavedAttachment={handleRemoveSavedProspect}
          pendingFiles={prospectPendingFiles}
          onAddPendingFile={(f) =>
            setProspectPendingFiles((prev) => [...prev, f])
          }
          onRemovePendingFile={(path) =>
            setProspectPendingFiles((prev) =>
              prev.filter((f) => f.path !== path),
            )
          }
          pendingUrls={prospectPendingUrls}
          onAddPendingUrl={(u) =>
            setProspectPendingUrls((prev) => [...prev, u])
          }
          onRemovePendingUrl={(u) =>
            setProspectPendingUrls((prev) => prev.filter((x) => x !== u))
          }
          expanded={prospectExpanded}
          onToggle={() => setProspectExpanded((v) => !v)}
        />

        {/* Call context */}
        <ContextSection
          label="Call context"
          notesPlaceholder="Market research, competitive landscape, hypothesis you're testing…"
          notes={callNotes}
          onNotesChange={setCallNotes}
          savedAttachments={callSaved}
          onRemoveSavedAttachment={handleRemoveSavedCall}
          pendingFiles={callPendingFiles}
          onAddPendingFile={(f) =>
            setCallPendingFiles((prev) => [...prev, f])
          }
          onRemovePendingFile={(path) =>
            setCallPendingFiles((prev) =>
              prev.filter((f) => f.path !== path),
            )
          }
          pendingUrls={callPendingUrls}
          onAddPendingUrl={(u) => setCallPendingUrls((prev) => [...prev, u])}
          onRemovePendingUrl={(u) =>
            setCallPendingUrls((prev) => prev.filter((x) => x !== u))
          }
          expanded={callExpanded}
          onToggle={() => setCallExpanded((v) => !v)}
        />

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
