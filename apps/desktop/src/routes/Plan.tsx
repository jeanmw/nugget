import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import {
  attachFileToSession,
  attachUrlToSession,
  createPlannedSession,
  listAttachments,
  listCustomModes,
  listPlannedSessions,
  removeAttachment,
  startRecordingFromPlan,
  suggestCallPlan,
  updatePlannedSession,
} from "@/lib/ipc";
import type {
  AttachmentRow,
  BuiltinMode,
  CustomMode,
  SessionMode,
} from "@/lib/types";
import {
  DISCOVERY_MODE,
  sessionModeEquals,
  sessionModeFromWire,
  sessionModeToWire,
} from "@/lib/types";
import Button from "@/components/Button";
import PageHeader from "@/components/PageHeader";
import Breadcrumb from "@/components/Breadcrumb";
import AttachmentsSection, { type PendingFile } from "@/components/AttachmentsSection";

// Built-in modes shown in the planner's mode picker, with the same emoji +
// one-liner treatment as custom modes so the whole selector reads uniformly.
const BUILTIN_MODE_META: { id: BuiltinMode; emoji: string; label: string; desc: string }[] = [
  {
    id: "discovery",
    emoji: "🔍",
    label: "Discovery",
    desc: "Customer research — learn what matters before you build.",
  },
  {
    id: "sales",
    emoji: "💼",
    label: "Sales",
    desc: "Commercial conversation with a prospect you've already qualified for interest.",
  },
  {
    id: "fundraising",
    emoji: "💰",
    label: "Fundraising",
    desc: "Investor pitch — sharpen your narrative and field hard questions.",
  },
  {
    id: "general",
    emoji: "🎧",
    label: "Auto-detect",
    desc: "Detects the call type and switches to the matching coach — neutral observations until then.",
  },
];

// Max agenda questions. Kept in sync with the backend cap in
// `sanitize_call_plan` (commands.rs) — raising one without the other would
// let the UI accept questions the backend then silently drops on save.
const MAX_AGENDA_QUESTIONS = 30;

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

  const [mode, setMode] = useState<SessionMode>(() => {
    const stored = localStorage.getItem("nugget.lastMode");
    return stored ? sessionModeFromWire(stored) : DISCOVERY_MODE;
  });
  const [title, setTitle] = useState(defaultSessionTitle());
  const [questions, setQuestions] = useState<string[]>([""]);
  const [durationStr, setDurationStr] = useState("");
  const [customModes, setCustomModes] = useState<CustomMode[]>([]);

  // Unified context state
  const [prospectNotes, setProspectNotes] = useState("");
  const [callNotes, setCallNotes] = useState("");
  const [contextExpanded, setContextExpanded] = useState(true);
  const [savedAttachments, setSavedAttachments] = useState<AttachmentRow[]>([]);
  const [pendingFiles, setPendingFiles] = useState<PendingFile[]>([]);
  const [pendingUrls, setPendingUrls] = useState<string[]>([]);

  const [saving, setSaving] = useState(false);
  const [starting, setStarting] = useState(false);
  const [suggesting, setSuggesting] = useState(false);
  const [suggestHint, setSuggestHint] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  const titleRef = useRef<HTMLInputElement | null>(null);
  const questionRefs = useRef<Map<number, HTMLInputElement>>(new Map());

  // Auto-suggest enabled when any context is present
  const hasContext =
    prospectNotes.trim().length > 0 ||
    callNotes.trim().length > 0 ||
    savedAttachments.length > 0 ||
    pendingFiles.length > 0 ||
    pendingUrls.length > 0;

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
        if (session.mode) setMode(sessionModeFromWire(session.mode));
        setQuestions(session.callPlan.length > 0 ? session.callPlan : [""]);
        if (session.plannedDurationSec && session.plannedDurationSec > 0) {
          setDurationStr(String(Math.round(session.plannedDurationSec / 60)));
        }
        if (session.prospectContext) {
          setProspectNotes(session.prospectContext);
        }
        if (session.callContext) {
          setCallNotes(session.callContext);
        }
      })
      .catch((e) => setLoadError(String(e)));

    listAttachments(editId)
      .then((attachments) => {
        if (attachments.length > 0) {
          setSavedAttachments(attachments);
        }
      })
      .catch(() => {});
  }, [editId]);

  // User-created custom modes are selectable here alongside the built-ins.
  useEffect(() => {
    listCustomModes()
      .then(setCustomModes)
      .catch(() => setCustomModes([]));
  }, []);

  function addRow(): void {
    if (questions.length >= MAX_AGENDA_QUESTIONS) return;
    setQuestions((prev) => [...prev, ""]);
  }

  function updateRow(idx: number, value: string): void {
    setQuestions((prev) => prev.map((q, i) => (i === idx ? value : q)));
  }

  function deleteRow(idx: number): void {
    const next = questions.filter((_, i) => i !== idx);
    setQuestions(next.length > 0 ? next : [""]);
  }

  function moveRow(idx: number, dir: -1 | 1): void {
    setQuestions((prev) => {
      const j = idx + dir;
      if (j < 0 || j >= prev.length) return prev;
      const next = [...prev];
      [next[idx], next[j]] = [next[j]!, next[idx]!];
      return next;
    });
  }

  function clearAll(): void {
    setQuestions([""]);
  }

  async function handleAutoSuggest(): Promise<void> {
    if (!hasContext || suggesting) return;
    setSuggesting(true);
    setSuggestHint(null);
    try {
      const result = await suggestCallPlan(prospectNotes, callNotes, mode);
      if (result.insufficientContext) {
        setSuggestHint(result.message ?? "Add more context and try again.");
      } else if (result.questions.length > 0) {
        setQuestions(result.questions);
        setSuggestHint(null);
      } else {
        setSuggestHint("Got an empty draft back — try again.");
      }
    } catch (e) {
      setSuggestHint(String(e));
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
    mode: SessionMode;
  } {
    const cleanPlan = questions
      .map((q) => q.trim())
      .filter((q) => q.length > 0);
    const durationMin = parseDurationMinutes(durationStr);
    localStorage.setItem("nugget.lastMode", sessionModeToWire(mode));
    return {
      title: title.trim() || defaultSessionTitle(),
      callPlan: cleanPlan,
      plannedDurationSec: durationMin != null ? durationMin * 60 : undefined,
      prospectContext: prospectNotes.trim() || undefined,
      callContext: callNotes.trim() || undefined,
      mode,
    };
  }

  async function flushPendingAttachments(sessionId: string): Promise<void> {
    await Promise.all([
      ...pendingFiles.map((f) => attachFileToSession(sessionId, f.path)),
      ...pendingUrls.map((u) => attachUrlToSession(sessionId, u)),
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
  }, [editId, isEditMode, navigate, title, questions, durationStr, prospectNotes, callNotes, pendingFiles, pendingUrls, mode]);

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
  }, [editId, isEditMode, navigate, title, questions, durationStr, prospectNotes, callNotes, pendingFiles, pendingUrls, mode]);

  async function handleRemoveSaved(id: number): Promise<void> {
    await removeAttachment(id);
    setSavedAttachments((prev) => prev.filter((a) => a.id !== id));
  }

  // Build context section count text for collapsed state
  function contextCountText(): string {
    const hasNotes = prospectNotes.trim().length > 0 || callNotes.trim().length > 0;
    const fileCount = savedAttachments.filter((a) => a.kind === "file").length + pendingFiles.length;
    const urlCount = savedAttachments.filter((a) => a.kind === "url").length + pendingUrls.length;
    const parts: string[] = [];
    if (hasNotes) parts.push("notes");
    if (fileCount > 0) parts.push(`${fileCount} ${fileCount === 1 ? "file" : "files"}`);
    if (urlCount > 0) parts.push(`${urlCount} ${urlCount === 1 ? "link" : "links"}`);
    return parts.length > 0 ? parts.join(", ") : "";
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

  const countText = contextCountText();

  // Built-ins + custom modes as one uniform list so the selector renders the
  // same chip treatment for every mode.
  const modeOptions: { mode: SessionMode; emoji: string; label: string; desc: string }[] = [
    ...BUILTIN_MODE_META.map((b) => ({
      mode: { kind: "builtin", id: b.id } as SessionMode,
      emoji: b.emoji,
      label: b.label,
      desc: b.desc,
    })),
    ...customModes.map((cm) => ({
      mode: { kind: "custom", id: cm.id } as SessionMode,
      emoji: cm.emoji,
      label: cm.label,
      desc: cm.one_liner,
    })),
  ];
  const selectedMode = modeOptions.find((o) => sessionModeEquals(o.mode, mode)) ?? null;

  return (
    <>
      <PageHeader
        title="Plan your call"
        subtitle="Build your agenda now. Start recording when you're ready — could be later, could be right now."
        leading={
          <Breadcrumb
            items={[
              { label: "Home", to: "/" },
              { label: "Calls", to: "/sessions" },
              { label: "Plan" },
            ]}
          />
        }
      />
      <div className="flex flex-col items-center bg-surface-0 px-8 pt-8 pb-24">
      <motion.div
        initial={{ opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.3, ease: [0.2, 0.8, 0.2, 1] }}
        className="w-full max-w-lg"
      >

        {/* Mode selector — built-ins and custom modes share one chip
            treatment; the description below names the selected mode so the
            two are unmistakably tied even when the chips wrap. */}
        <div className="mt-6">
          <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
            Session type
          </label>
          <div className="mt-2 flex flex-wrap gap-1.5">
            {modeOptions.map((opt) => {
              const isActive = sessionModeEquals(mode, opt.mode);
              return (
                <button
                  key={`${opt.mode.kind}:${opt.mode.id}`}
                  type="button"
                  onClick={() => setMode(opt.mode)}
                  className={`inline-flex items-center gap-1.5 rounded-md border px-3 py-1.5 text-xs font-medium transition-colors ${
                    isActive
                      ? "border-accent bg-accent/10 text-accent"
                      : "border-border-subtle text-text-muted hover:bg-surface-1 hover:text-text-primary"
                  }`}
                >
                  <span aria-hidden="true">{opt.emoji}</span>
                  <span className="max-w-[12rem] truncate">{opt.label}</span>
                </button>
              );
            })}
          </div>
          {selectedMode && (
            <p className="mt-2 text-[11px] text-text-faint">
              <span className="font-semibold text-text-muted">
                {selectedMode.label}
              </span>
              {" — "}
              {selectedMode.desc}
            </p>
          )}
        </div>

        {/* Title */}
        <div className="mt-6">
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

        {/* Context section */}
        <div className="mt-6">
          <button
            type="button"
            onClick={() => setContextExpanded((v) => !v)}
            className="flex w-full items-center justify-between rounded-lg border border-border-subtle bg-surface-1 px-4 py-2.5 text-left transition-colors hover:bg-surface-2"
            style={{ minHeight: "40px" }}
          >
            <div className="flex items-center gap-2">
              <span className="text-[11px] font-semibold uppercase tracking-[0.14em] text-text-primary">
                Context
              </span>
              {countText && !contextExpanded && (
                <span className="text-[11px] text-text-faint">· {countText}</span>
              )}
            </div>
            <svg
              xmlns="http://www.w3.org/2000/svg"
              viewBox="0 0 16 16"
              fill="currentColor"
              className={`h-3.5 w-3.5 flex-shrink-0 text-text-faint transition-transform duration-150 ${
                contextExpanded ? "rotate-90" : ""
              }`}
            >
              <path
                fillRule="evenodd"
                d="M6.22 4.22a.75.75 0 0 1 1.06 0l3.25 3.25a.75.75 0 0 1 0 1.06l-3.25 3.25a.75.75 0 0 1-1.06-1.06L8.94 8 6.22 5.28a.75.75 0 0 1 0-1.06Z"
                clipRule="evenodd"
              />
            </svg>
          </button>

          <AnimatePresence initial={false}>
            {contextExpanded && (
              <motion.div
                key="context-body"
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: "auto" }}
                exit={{ opacity: 0, height: 0 }}
                transition={{ duration: 0.15 }}
                className="overflow-hidden"
              >
                <div className="mt-2 space-y-4 rounded-lg border border-border-subtle bg-surface-1 p-4">
                  {/* About the prospect */}
                  <div>
                    <label className="text-[11px] font-medium text-text-faint">
                      About the prospect
                    </label>
                    <textarea
                      value={prospectNotes}
                      onChange={(e) => setProspectNotes(e.target.value)}
                      placeholder="Who is this person? Their role, company, what you already know about them…"
                      rows={3}
                      className="mt-1.5 w-full resize-none rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                    />
                  </div>

                  {/* Context for this call */}
                  <div>
                    <label className="text-[11px] font-medium text-text-faint">
                      Context for this call
                    </label>
                    <textarea
                      value={callNotes}
                      onChange={(e) => setCallNotes(e.target.value)}
                      placeholder="What is this call about? Specific topics, deep research, market analysis…"
                      rows={3}
                      className="mt-1.5 w-full resize-none rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                    />
                  </div>

                  {/* Shared attachments */}
                  <div className="border-t border-border-subtle pt-4">
                    <AttachmentsSection
                      savedAttachments={savedAttachments}
                      onRemoveSavedAttachment={handleRemoveSaved}
                      pendingFiles={pendingFiles}
                      onAddPendingFile={(f) =>
                        setPendingFiles((prev) => [...prev, f])
                      }
                      onRemovePendingFile={(path) =>
                        setPendingFiles((prev) =>
                          prev.filter((f) => f.path !== path),
                        )
                      }
                      pendingUrls={pendingUrls}
                      onAddPendingUrl={(u) =>
                        setPendingUrls((prev) => [...prev, u])
                      }
                      onRemovePendingUrl={(u) =>
                        setPendingUrls((prev) => prev.filter((x) => x !== u))
                      }
                    />
                  </div>
                </div>
              </motion.div>
            )}
          </AnimatePresence>
        </div>

        {/* Agenda */}
        <div className="mt-6">
          <div className="flex items-baseline justify-between">
            <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
              Agenda
            </label>
            <button
              type="button"
              onClick={() => void handleAutoSuggest()}
              disabled={!hasContext || suggesting}
              title={
                !hasContext
                  ? "Add prospect or call context above to auto-suggest agenda questions."
                  : undefined
              }
              className="text-[11px] font-medium text-accent transition-opacity hover:opacity-80 disabled:cursor-not-allowed disabled:opacity-40"
            >
              {suggesting ? "Drafting…" : "Auto-suggest"}
            </button>
          </div>
          {suggestHint && (
            <p className="mt-1 text-[11px] text-text-muted">{suggestHint}</p>
          )}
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
                      if (q.trim().length > 0 && questions.length < MAX_AGENDA_QUESTIONS) {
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
                {questions.length > 1 && (
                  <div className="flex flex-shrink-0 items-center">
                    <button
                      type="button"
                      onClick={() => moveRow(idx, -1)}
                      disabled={idx === 0}
                      className="px-1 leading-none text-text-faint transition-colors hover:text-text-primary disabled:opacity-30 disabled:hover:text-text-faint"
                      title="Move up"
                      aria-label="Move question up"
                    >
                      &#x2191;
                    </button>
                    <button
                      type="button"
                      onClick={() => moveRow(idx, 1)}
                      disabled={idx === questions.length - 1}
                      className="px-1 leading-none text-text-faint transition-colors hover:text-text-primary disabled:opacity-30 disabled:hover:text-text-faint"
                      title="Move down"
                      aria-label="Move question down"
                    >
                      &#x2193;
                    </button>
                  </div>
                )}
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
              disabled={questions.length >= MAX_AGENDA_QUESTIONS}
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
    </>
  );
}
