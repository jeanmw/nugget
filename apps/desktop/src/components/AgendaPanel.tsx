import { useCallback, useRef, useState } from "react";
import { updateSessionAgenda } from "@/lib/ipc";
import type { AgendaQuestion } from "@/lib/types";

interface AgendaPanelProps {
  questions: AgendaQuestion[];
  sessionId: string | null;
  onQuestionsChange: (questions: AgendaQuestion[]) => void;
}

export default function AgendaPanel({
  questions,
  sessionId,
  onQuestionsChange,
}: AgendaPanelProps): JSX.Element {
  const [collapsed, setCollapsed] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editDraft, setEditDraft] = useState("");
  const preEditTextRef = useRef("");

  const covered = questions.filter((q) => q.covered).length;
  const total = questions.length;

  const persist = useCallback(
    (qs: AgendaQuestion[]) => {
      if (!sessionId) return;
      updateSessionAgenda(
        sessionId,
        qs.map((q) => ({ text: q.text, covered: q.covered })),
      ).catch(() => {});
    },
    [sessionId],
  );

  const handleToggleCovered = useCallback(
    (id: string) => {
      const next = questions.map((q) =>
        q.id === id ? { ...q, covered: !q.covered } : q,
      );
      onQuestionsChange(next);
      persist(next);
    },
    [questions, onQuestionsChange, persist],
  );

  const handleRemove = useCallback(
    (id: string) => {
      const next = questions.filter((q) => q.id !== id);
      onQuestionsChange(next);
      persist(next);
    },
    [questions, onQuestionsChange, persist],
  );

  const handleStartEdit = useCallback((id: string, text: string) => {
    preEditTextRef.current = text;
    setEditingId(id);
    setEditDraft(text);
  }, []);

  const handleCommitEdit = useCallback(
    (id: string) => {
      const trimmed = editDraft.trim();
      setEditingId(null);
      if (!trimmed) {
        // Remove empty question (includes newly-added ones the user bailed on)
        const next = questions.filter((q) => q.id !== id);
        onQuestionsChange(next);
        persist(next);
        return;
      }
      const next = questions.map((q) =>
        q.id === id ? { ...q, text: trimmed } : q,
      );
      onQuestionsChange(next);
      persist(next);
    },
    [editDraft, questions, onQuestionsChange, persist],
  );

  const handleCancelEdit = useCallback(
    (id: string) => {
      setEditingId(null);
      // If the question was newly added (original text was empty), remove it
      if (!preEditTextRef.current.trim()) {
        const next = questions.filter((q) => q.id !== id);
        onQuestionsChange(next);
        // Don't persist — the empty question was never saved
      }
      // Otherwise just close; the original text remains unchanged in state
    },
    [questions, onQuestionsChange],
  );

  const handleAddQuestion = useCallback(() => {
    const newId = crypto.randomUUID();
    const next = [...questions, { id: newId, text: "", covered: false }];
    onQuestionsChange(next);
    preEditTextRef.current = "";
    setEditingId(newId);
    setEditDraft("");
  }, [questions, onQuestionsChange]);

  // Commit the current edit and immediately open a new empty row.
  // Done atomically (single questions array mutation) to avoid the
  // stale-closure problem of calling handleCommitEdit + handleAddQuestion
  // sequentially with two separate state updates.
  const handleCommitAndAdd = useCallback(
    (id: string) => {
      const trimmed = editDraft.trim();
      const committed = trimmed
        ? questions.map((q) => (q.id === id ? { ...q, text: trimmed } : q))
        : questions.filter((q) => q.id !== id);
      persist(committed);
      if (trimmed) {
        const newId = crypto.randomUUID();
        const withNew = [...committed, { id: newId, text: "", covered: false }];
        onQuestionsChange(withNew);
        preEditTextRef.current = "";
        setEditingId(newId);
        setEditDraft("");
      } else {
        onQuestionsChange(committed);
        setEditingId(null);
      }
    },
    [editDraft, questions, onQuestionsChange, persist],
  );

  return (
    <div className="border-b border-border-subtle bg-surface-1">
      {/* Header row — always visible, ~36px */}
      <div className="flex h-9 items-center justify-between px-8">
        <span className="text-[10px] font-medium uppercase tracking-[0.14em] text-text-faint">
          Agenda
        </span>
        <div className="flex items-center gap-3">
          {total > 0 && (
            <span className="text-[10px] tabular-nums text-text-faint">
              {covered} of {total} covered
            </span>
          )}
          <button
            type="button"
            onClick={() => setCollapsed((v) => !v)}
            className="flex h-5 w-5 items-center justify-center rounded text-[10px] text-text-faint transition-colors hover:bg-surface-2 hover:text-text-primary"
            aria-label={collapsed ? "Expand agenda" : "Collapse agenda"}
          >
            {collapsed ? "▼" : "▲"}
          </button>
        </div>
      </div>

      {/* Body — max ~84px so total panel stays within ~120px */}
      {!collapsed && (
        <div
          style={{ maxHeight: "84px", overflowY: "auto" }}
          className="pb-2"
        >
          {questions.length === 0 ? (
            <p className="px-8 pb-1 text-xs text-text-faint">
              No agenda — add questions as you think of them
            </p>
          ) : (
            <ul className="space-y-0.5 px-8">
              {questions.map((q) => (
                <li key={q.id} className="group flex items-start gap-2 py-0.5">
                  {/* Covered toggle */}
                  <button
                    type="button"
                    onClick={() => handleToggleCovered(q.id)}
                    className="mt-0.5 flex-shrink-0 text-xs leading-none text-text-faint transition-colors hover:text-text-primary"
                    aria-label={q.covered ? "Mark uncovered" : "Mark covered"}
                  >
                    {q.covered ? "☑" : "☐"}
                  </button>

                  {/* Inline text edit */}
                  {editingId === q.id ? (
                    <textarea
                      value={editDraft}
                      onChange={(e) => setEditDraft(e.target.value)}
                      onBlur={() => handleCommitEdit(q.id)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && !e.shiftKey) {
                          e.preventDefault();
                          handleCommitAndAdd(q.id);
                        } else if (e.key === "Escape") {
                          e.preventDefault();
                          handleCancelEdit(q.id);
                        }
                      }}
                      autoFocus
                      rows={1}
                      className="flex-1 resize-none bg-transparent text-xs leading-snug text-text-primary outline-none"
                    />
                  ) : (
                    <button
                      type="button"
                      onClick={() => handleStartEdit(q.id, q.text)}
                      className={`flex-1 text-left text-xs leading-snug transition-colors hover:text-text-primary ${
                        q.covered
                          ? "text-text-faint line-through"
                          : "text-text-primary"
                      }`}
                    >
                      {q.text || (
                        <span className="italic text-text-faint">empty</span>
                      )}
                    </button>
                  )}

                  {/* Remove (visible on row hover) */}
                  <button
                    type="button"
                    onClick={() => handleRemove(q.id)}
                    className="mt-0.5 hidden flex-shrink-0 text-sm leading-none text-text-faint transition-colors hover:text-text-primary group-hover:block"
                    aria-label="Remove question"
                  >
                    ×
                  </button>
                </li>
              ))}
            </ul>
          )}

          <button
            type="button"
            onClick={handleAddQuestion}
            className="mt-1 px-8 text-xs text-text-faint transition-colors hover:text-text-primary"
          >
            + Add question
          </button>
        </div>
      )}
    </div>
  );
}
