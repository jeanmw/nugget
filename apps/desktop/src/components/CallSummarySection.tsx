import { useState } from "react";
import { useNavigate } from "react-router-dom";
import { regenerateAudit } from "@/lib/ipc";
import type { Audit as AuditType } from "@/lib/types";

interface CallSummarySectionProps {
  audit: AuditType | null;
  /** True while audit generation is running (just stopped session). */
  loading: boolean;
  sessionId: string;
  /** Founder context string from settings. Empty/null → show settings hint. */
  founderContext: string | null;
  onAuditRegenerated: (audit: AuditType) => void;
}

/** Renders the Call Summary section of the post-call review page.
 *
 *  Three states:
 *  - loading: audit generation in progress ("Summary in progress…")
 *  - ready with callSummary: shows headline + bullets + next steps
 *  - audit exists but no callSummary: shows "Generate summary" button
 */
export default function CallSummarySection({
  audit,
  loading,
  sessionId,
  founderContext,
  onAuditRegenerated,
}: CallSummarySectionProps): JSX.Element {
  const navigate = useNavigate();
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

      {loading ? (
        <div className="flex items-center gap-3 py-4 text-sm text-text-muted">
          <div className="h-4 w-4 animate-spin rounded-full border-2 border-accent border-t-transparent" />
          Summary in progress…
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

          {!founderContext && (
            <p className="mt-5 text-xs text-text-faint">
              Add your background in{" "}
              <button
                type="button"
                onClick={() => navigate("/settings")}
                className="text-text-muted underline-offset-2 hover:underline"
              >
                Settings
              </button>{" "}
              to make summaries sharper. →
            </p>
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
