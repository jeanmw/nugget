import { useEffect, useState } from "react";
import { useParams, useNavigate } from "react-router-dom";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { save } from "@tauri-apps/plugin-dialog";
import { exportSession, getAudit, type ExportFormat } from "@/lib/ipc";
import ScoreChip from "@/components/ScoreChip";
import QuoteBlock from "@/components/QuoteBlock";
import Button from "@/components/Button";
import type { Audit as AuditType } from "@/lib/types";

type LoadState = "loading" | "ready" | "generating" | "error";

export default function Audit(): JSX.Element {
  const { id } = useParams<{ id: string }>();
  const navigate = useNavigate();
  const [audit, setAudit] = useState<AuditType | null>(null);
  const [loadState, setLoadState] = useState<LoadState>("loading");
  const [exportOpen, setExportOpen] = useState(false);
  const [exportBusy, setExportBusy] = useState(false);
  const [exportError, setExportError] = useState<string | null>(null);

  async function handleExport(
    format: ExportFormat,
    suggestedName: string,
  ): Promise<void> {
    if (!id) return;
    setExportError(null);
    setExportOpen(false);
    setExportBusy(true);
    try {
      const isJson = format === "transcript_json";
      const path = await save({
        defaultPath: suggestedName,
        filters: [
          isJson
            ? { name: "JSON", extensions: ["json"] }
            : { name: "Markdown", extensions: ["md"] },
        ],
      });
      if (!path) return; // user cancelled
      await exportSession(id, format, path);
    } catch (e) {
      setExportError(e instanceof Error ? e.message : String(e));
    } finally {
      setExportBusy(false);
    }
  }

  useEffect(() => {
    if (!id) return;

    getAudit(id)
      .then((data) => {
        setAudit(data);
        setLoadState("ready");
      })
      .catch(() => {
        setLoadState("generating");
      });
  }, [id]);

  // Listen for audit_ready in case the audit finishes while we're on this page
  useEffect(() => {
    if (loadState === "ready") return;

    let unlisten: UnlistenFn | undefined;

    listen<{ session_id: string; audit: AuditType }>(
      "session:audit_ready",
      (event) => {
        if (event.payload.session_id === id) {
          setAudit(event.payload.audit);
          setLoadState("ready");
        }
      },
    ).then((u) => {
      unlisten = u;
    });

    // Poll every 3 seconds in case we missed the event
    const interval = setInterval(() => {
      if (!id) return;
      getAudit(id)
        .then((data) => {
          setAudit(data);
          setLoadState("ready");
          clearInterval(interval);
        })
        .catch(() => {});
    }, 3000);

    return () => {
      unlisten?.();
      clearInterval(interval);
    };
  }, [id, loadState]);

  if (loadState === "loading") {
    return (
      <div className="flex min-h-screen items-center justify-center bg-surface-0">
        <p className="text-sm text-text-faint">Loading audit...</p>
      </div>
    );
  }

  if (loadState === "generating") {
    return (
      <div className="flex min-h-screen flex-col items-center justify-center bg-surface-0 px-8">
        <div className="max-w-md text-center">
          <div className="mx-auto mb-6 h-8 w-8 animate-spin rounded-full border-2 border-accent border-t-transparent" />
          <h2 className="text-lg font-medium text-text-primary">
            Generating Methodology Audit
          </h2>
          <p className="mt-2 text-sm text-text-muted">
            Claude is analyzing the full transcript. This typically takes 10-20
            seconds.
          </p>
          <Button
            size="sm"
            variant="ghost"
            className="mt-6"
            onClick={() => navigate(-1)}
          >
            Go back
          </Button>
        </div>
      </div>
    );
  }

  if (loadState === "error" || !audit) {
    return (
      <div className="flex min-h-screen flex-col items-center justify-center bg-surface-0 px-8">
        <div className="max-w-md text-center">
          <h2 className="text-lg font-medium text-text-primary">
            Audit not available
          </h2>
          <p className="mt-2 text-sm text-text-muted">
            Could not load the methodology audit for this session.
          </p>
          <Button
            size="sm"
            variant="secondary"
            className="mt-6"
            onClick={() => navigate(-1)}
          >
            Go back
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="min-h-screen bg-surface-0">
      <header className="sticky top-0 z-10 flex items-center justify-between border-b border-border-subtle bg-surface-0/80 px-10 py-4 backdrop-blur">
        <div className="flex items-center gap-3">
          <button
            onClick={() => navigate(-1)}
            className="flex items-center gap-1 text-sm text-text-faint transition-colors hover:text-text-primary"
          >
            <span className="text-lg leading-none">&larr;</span>
          </button>
          <span className="h-1.5 w-1.5 rounded-full bg-accent" />
          <span className="text-[10px] uppercase tracking-[0.24em] text-text-faint">
            Methodology Audit
          </span>
        </div>
        <div className="flex items-center gap-2">
          <div className="relative">
            <Button
              size="sm"
              variant="ghost"
              onClick={() => setExportOpen((v) => !v)}
              disabled={exportBusy}
            >
              {exportBusy ? "Exporting…" : "Export"}
            </Button>
            {exportOpen && (
              <>
                {/* click-away overlay */}
                <div
                  className="fixed inset-0 z-40"
                  onClick={() => setExportOpen(false)}
                />
                <div className="absolute right-0 top-full z-50 mt-1 min-w-[220px] overflow-hidden rounded-lg border border-border-subtle bg-surface-1 py-1 shadow-xl shadow-black/40">
                  <button
                    type="button"
                    onClick={() => handleExport("transcript_md", "transcript.md")}
                    className="block w-full px-4 py-2 text-left text-xs text-text-primary transition-colors hover:bg-surface-2"
                  >
                    Transcript (markdown)
                  </button>
                  <button
                    type="button"
                    onClick={() => handleExport("audit_md", "audit.md")}
                    className="block w-full px-4 py-2 text-left text-xs text-text-primary transition-colors hover:bg-surface-2"
                  >
                    Summary (markdown)
                  </button>
                  <button
                    type="button"
                    onClick={() => handleExport("both_md", "session.md")}
                    className="block w-full px-4 py-2 text-left text-xs text-text-primary transition-colors hover:bg-surface-2"
                  >
                    Both combined (markdown)
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      handleExport("transcript_json", "transcript.json")
                    }
                    className="block w-full px-4 py-2 text-left text-xs text-text-primary transition-colors hover:bg-surface-2"
                  >
                    Transcript (JSON)
                  </button>
                </div>
              </>
            )}
          </div>
          <Button
            size="sm"
            disabled
            title="Coming soon — use Export to share a file manually"
          >
            Share
          </Button>
        </div>
      </header>

      {exportError && (
        <div className="border-b border-signal-critical/30 bg-signal-critical/10 px-10 py-2 text-xs text-signal-critical">
          Export failed: {exportError}
        </div>
      )}

      <article className="mx-auto max-w-3xl px-10 pb-24 pt-16">
        <div className="text-[10px] uppercase tracking-[0.24em] text-text-faint">
          {new Date(audit.createdAt).toLocaleDateString("en-US", {
            year: "numeric",
            month: "long",
            day: "numeric",
          })}
        </div>
        <h1 className="mt-6 font-serif text-5xl leading-[1.05] tracking-tightest text-text-primary">
          {audit.headline}
        </h1>
        <p className="mt-8 max-w-2xl text-lg leading-relaxed text-text-muted">
          {audit.summary}
        </p>

        <section className="mt-16">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Scorecard
          </div>
          <div className="grid grid-cols-2 gap-3 md:grid-cols-3">
            <ScoreChip
              label="Specificity"
              value={audit.scorecard.specificityScore}
              format="percent"
              tone="good"
              hint="Share of answers grounded in real past events."
            />
            <ScoreChip
              label="Past Evidence"
              value={audit.scorecard.pastEvidenceScore}
              format="percent"
              tone="warn"
              hint="Answers about things that actually happened."
            />
            <ScoreChip
              label="Founder Talk"
              value={audit.scorecard.founderTalkRatio}
              format="percent"
              tone="good"
              hint="Lower is usually better. Target: under 40%."
            />
            <ScoreChip
              label="Leading Qs"
              value={audit.scorecard.leadingQuestionRate}
              format="percent"
              tone="warn"
              hint="Questions that imply the answer you want."
            />
            <ScoreChip
              label="Hypothetical Accept"
              value={audit.scorecard.hypotheticalAcceptanceRate}
              format="percent"
              tone="critical"
              hint="Future-tense promises treated as evidence."
            />
          </div>
        </section>

        <section className="mt-20 flex flex-col gap-14">
          {audit.highlights.map((h, i) => (
            <QuoteBlock
              key={i}
              quote={h.quote}
              attribution={h.headline}
              commentary={h.commentary}
              kind={h.kind}
            />
          ))}
        </section>

        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Follow-ups you skipped
          </div>
          <ol className="flex flex-col gap-8">
            {audit.missedFollowups.map((f, i) => (
              <li
                key={i}
                className="grid grid-cols-[32px_1fr] gap-4 border-t border-border-subtle pt-6"
              >
                <span className="font-serif text-2xl text-text-faint">
                  {String(i + 1).padStart(2, "0")}
                </span>
                <div>
                  <div className="font-serif text-xl leading-snug text-text-primary">
                    {f.prompt}
                  </div>
                  <p className="mt-2 text-sm leading-relaxed text-text-muted">
                    {f.rationale}
                  </p>
                </div>
              </li>
            ))}
          </ol>
        </section>

        <section className="mt-20">
          <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
            Ask next time
          </div>
          <ul className="flex flex-col gap-4 border-t border-border-subtle pt-6">
            {audit.recommendedNextQuestions.map((q, i) => (
              <li
                key={i}
                className="font-serif text-xl leading-snug text-text-primary"
              >
                &ldquo;{q}&rdquo;
              </li>
            ))}
          </ul>
        </section>
      </article>
    </div>
  );
}
