import { useState } from "react";
import { regenerateAudit } from "@/lib/ipc";
import type { Audit as AuditType } from "@/lib/types";

interface CallSummarySectionProps {
  audit: AuditType | null;
  /** True while audit generation is running (just stopped session). */
  loading: boolean;
  /** True when audit was skipped — no transcript, or a General
   *  (listening) session. Terminal state. */
  skipped?: boolean;
  /** Why the audit was skipped ("no_transcript" | "general_mode"). */
  skipReason?: string | null;
  /** Non-null when audit generation failed. Shows error + retry. */
  auditError?: string | null;
  sessionId: string;
  onAuditRegenerated: (audit: AuditType) => void;
  /** Called when user clicks Retry after a failed audit. */
  onRetryAudit?: () => void;
}

export default function CallSummarySection({
  audit,
  loading,
  skipped,
  skipReason,
  auditError,
  sessionId,
  onAuditRegenerated,
  onRetryAudit,
}: CallSummarySectionProps): JSX.Element {
  const [regenerating, setRegenerating] = useState(false);
  const [regenError, setRegenError] = useState<string | null>(null);

  const callSummary = audit?.callSummary ?? null;

  async function handleRegenerate(): Promise<void> {
    if (regenerating) return;
    setRegenerating(true);
    setRegenError(null);
    try {
      const newAudit = await regenerateAudit(sessionId);
      onAuditRegenerated(newAudit);
    } catch (e) {
      setRegenError(String(e));
    } finally {
      setRegenerating(false);
    }
  }

  return (
    <section>
      <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
        Call Summary
      </div>

      {skipped ? (
        <p className="py-2 text-sm text-text-muted">
          {skipReason === "general_mode"
            ? "This was a General (listening) session — no summary or coaching report is generated."
            : "No transcript captured — nothing to summarize."}
        </p>
      ) : loading ? (
        <div className="flex items-center gap-3 py-4 text-sm text-text-muted">
          <div className="h-4 w-4 animate-spin rounded-full border-2 border-accent border-t-transparent" />
          Summary in progress… (usually 20–45 seconds)
        </div>
      ) : auditError ? (
        <div className="py-2">
          <p className="text-sm text-signal-error">
            Couldn't generate summary — {auditError}
          </p>
          <button
            type="button"
            onClick={() => {
              onRetryAudit?.();
              void handleRegenerate();
            }}
            className="mt-3 rounded-md border border-border-subtle px-4 py-1.5 text-sm text-text-muted transition-colors hover:border-text-faint hover:text-text-primary"
          >
            Retry
          </button>
        </div>
      ) : callSummary !== null ? (
        <div>
          <p className="text-base font-medium leading-snug text-text-primary">
            {callSummary.headline}
          </p>

          <ul className="mt-4 space-y-2">
            {callSummary.keyTakeaways.map((item, i) => (
              <li key={i} className="flex gap-2.5 text-sm text-text-primary">
                <span className="mt-1.5 h-1.5 w-1.5 flex-shrink-0 rounded-full bg-accent" />
                {item}
              </li>
            ))}
          </ul>

          {callSummary.nextSteps.length > 0 && (
            <div className="mt-5">
              <div className="mb-2 text-[10px] uppercase tracking-[0.14em] text-text-faint">
                Next steps
              </div>
              <ul className="space-y-1.5">
                {callSummary.nextSteps.map((step, i) => (
                  <li key={i} className="flex items-start gap-2.5 text-sm text-text-primary">
                    <span className="mt-0.5 h-4 w-4 flex-shrink-0 rounded border border-border-subtle" />
                    {step}
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      ) : audit !== null ? (
        <div>
          <p className="mb-4 text-sm text-text-muted">
            This session was recorded before summaries were available.
          </p>
          <button
            type="button"
            onClick={() => void handleRegenerate()}
            disabled={regenerating}
            className="rounded-md bg-accent px-4 py-2 text-sm font-medium text-surface-0 transition-opacity hover:opacity-90 disabled:opacity-50"
          >
            {regenerating ? "Generating…" : "Generate summary"}
          </button>
          {regenError && (
            <p className="mt-2 text-xs text-signal-error">{regenError}</p>
          )}
        </div>
      ) : null}
    </section>
  );
}
