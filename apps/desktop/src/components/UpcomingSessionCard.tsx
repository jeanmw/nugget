import { useState } from "react";
import type { PlannedSessionSummary } from "@/lib/types";
import Button from "@/components/Button";
import ModeBadge from "@/components/ModeBadge";

interface UpcomingSessionCardProps {
  session: PlannedSessionSummary;
  starting: boolean;
  onStartRecording: (id: string) => void;
  onEdit: (id: string) => void;
  onDelete: (id: string) => void;
  onDuplicate: (id: string) => void;
}

function formatDurationMin(sec: number): string {
  const m = Math.round(sec / 60);
  return `${m} min`;
}

export default function UpcomingSessionCard({
  session,
  starting,
  onStartRecording,
  onEdit,
  onDelete,
  onDuplicate,
}: UpcomingSessionCardProps): JSX.Element {
  const [confirmDelete, setConfirmDelete] = useState(false);

  const questionCount = session.callPlan.length;
  const agendaLabel =
    questionCount === 0
      ? "no agenda"
      : `${questionCount} question${questionCount !== 1 ? "s" : ""}`;

  return (
    <div className="group rounded-lg border border-border-subtle bg-surface-1/40 px-4 py-3 transition-colors hover:bg-surface-1">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="truncate text-sm font-medium text-text-primary">
              {session.title}
            </span>
            <span className="flex-shrink-0 rounded px-1.5 py-0.5 text-[9px] font-semibold uppercase tracking-[0.12em] text-text-faint ring-1 ring-border-subtle">
              planned
            </span>
            <ModeBadge mode={session.mode} size="sm" />
          </div>

          <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-xs text-text-faint">
            <span>{agendaLabel}</span>
            {session.plannedDurationSec && session.plannedDurationSec > 0 && (
              <span>{formatDurationMin(session.plannedDurationSec)}</span>
            )}
          </div>

          {session.prospectContext && (
            <p className="mt-1 truncate text-xs text-text-muted">
              {session.prospectContext}
            </p>
          )}
        </div>

        {/* Action area */}
        {confirmDelete ? (
          <div className="flex flex-shrink-0 items-center gap-1">
            <button
              type="button"
              className="rounded px-2 py-1 text-[10px] font-medium text-signal-error hover:bg-signal-error/10"
              onClick={() => onDelete(session.id)}
            >
              Confirm
            </button>
            <button
              type="button"
              className="rounded px-2 py-1 text-[10px] text-text-faint hover:bg-surface-2"
              onClick={() => setConfirmDelete(false)}
            >
              Cancel
            </button>
          </div>
        ) : (
          <div className="flex flex-shrink-0 items-center gap-1 opacity-0 transition-opacity group-hover:opacity-100">
            <button
              type="button"
              className="rounded p-1 text-text-faint hover:bg-surface-2 hover:text-signal-error"
              onClick={() => setConfirmDelete(true)}
              title="Delete plan"
            >
              <svg
                xmlns="http://www.w3.org/2000/svg"
                viewBox="0 0 16 16"
                fill="currentColor"
                className="h-3.5 w-3.5"
              >
                <path
                  fillRule="evenodd"
                  d="M5 3.25V4H2.75a.75.75 0 0 0 0 1.5h.3l.815 8.15A1.5 1.5 0 0 0 5.357 15h5.285a1.5 1.5 0 0 0 1.493-1.35l.815-8.15h.3a.75.75 0 0 0 0-1.5H11v-.75A2.25 2.25 0 0 0 8.75 1h-1.5A2.25 2.25 0 0 0 5 3.25Zm2.25-.75a.75.75 0 0 0-.75.75V4h3v-.75a.75.75 0 0 0-.75-.75h-1.5ZM6.05 6a.75.75 0 0 1 .787.713l.275 5.5a.75.75 0 0 1-1.498.075l-.275-5.5A.75.75 0 0 1 6.05 6Zm3.9 0a.75.75 0 0 1 .712.787l-.275 5.5a.75.75 0 0 1-1.498-.075l.275-5.5A.75.75 0 0 1 9.95 6Z"
                  clipRule="evenodd"
                />
              </svg>
            </button>
          </div>
        )}
      </div>

      <div className="mt-3 flex items-center gap-2">
        <Button
          size="sm"
          variant="primary"
          disabled={starting}
          onClick={() => onStartRecording(session.id)}
        >
          {starting ? "Starting…" : "Start recording"}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          onClick={() => onEdit(session.id)}
        >
          Edit plan
        </Button>
        <Button
          size="sm"
          variant="ghost"
          onClick={() => onDuplicate(session.id)}
        >
          Duplicate
        </Button>
      </div>
    </div>
  );
}
