import { useCallback, useEffect, useState } from "react";
import { motion } from "framer-motion";
import Button from "@/components/Button";
import Card from "@/components/Card";
import PageHeader from "@/components/PageHeader";
import Breadcrumb from "@/components/Breadcrumb";
import CollapsibleSection from "@/components/CollapsibleSection";
import { getTrendsReport, type TrendsReport } from "@/lib/ipc";

/** What you do across calls, rather than on one of them.
 *
 *  Findings-first, receipts below — the same shape as a single call's report.
 *  Every number in a finding is checkable against the receipts table, because
 *  the patterns are found by a SQL GROUP BY and the model only phrases them.
 *  A mode with too few calls is simply absent rather than padded out. */
export default function Trends(): JSX.Element {
  const [report, setReport] = useState<TrendsReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async (refresh: boolean): Promise<void> => {
    setLoading(true);
    setError(null);
    try {
      setReport(await getTrendsReport(refresh));
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load(false);
  }, [load]);

  const hasFindings = (report?.modes.length ?? 0) > 0;

  return (
    <>
      <PageHeader
        title="Across your calls"
        leading={<Breadcrumb items={[{ label: "Home", to: "/" }, { label: "Across your calls" }]} />}
        actions={
          <Button size="sm" variant="ghost" disabled={loading} onClick={() => void load(true)}>
            {loading ? "Working…" : "Refresh"}
          </Button>
        }
      />

      <div className="flex flex-col items-center bg-surface-0 px-8 pt-8 pb-24">
        <motion.div
          initial={{ opacity: 0, y: 8 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.3, ease: [0.2, 0.8, 0.2, 1] }}
          className="w-full max-w-2xl"
        >
          {loading && !report && (
            <p className="text-sm text-text-faint">Reading your calls…</p>
          )}

          {error && <p className="text-sm text-signal-critical">{error}</p>}

          {report && !hasFindings && (
            <Card className="px-6 py-5">
              <p className="text-sm text-text-primary">
                Not enough calls yet to see a pattern.
              </p>
              <p className="mt-2 text-xs leading-relaxed text-text-muted">
                A habit needs to show up in at least three calls of the same
                type before it&rsquo;s worth calling a habit. You have{" "}
                {report.totalCalls} recorded{" "}
                {report.totalCalls === 1 ? "call" : "calls"} so far.
              </p>
            </Card>
          )}

          {report?.modes.map((m) => (
            <section key={m.mode} className="mb-8">
              <div className="mb-2 flex items-baseline gap-2">
                <h2 className="font-serif text-xl text-text-primary">{m.label}</h2>
                <span className="text-xs text-text-faint">
                  {m.calls} {m.calls === 1 ? "call" : "calls"}
                </span>
              </div>

              {m.moments.length > 0 && (
                <div className="mb-4">
                  <div className="mb-1.5 text-[10px] uppercase tracking-[0.14em] text-text-faint">
                    What went well
                  </div>
                  {m.moments.map((mo, i) => (
                    <Card key={i} className="mb-2 border-accent/20 bg-accent/5 px-6 py-3">
                      <div className="text-xs text-text-primary">{mo.headline}</div>
                      <div className="mt-1 border-l-2 border-accent/30 pl-2 text-xs italic text-text-muted">
                        &ldquo;{mo.quote}&rdquo;
                      </div>
                      <div className="mt-1 text-[10px] text-text-faint">{mo.callTitle}</div>
                    </Card>
                  ))}
                </div>
              )}
              {m.findings.length > 0 && (
                <div className="mb-1.5 text-[10px] uppercase tracking-[0.14em] text-text-faint">
                  What keeps coming up
                </div>
              )}
              {m.findings.map((f, i) => (
                <Card key={i} className="mb-2 px-6 py-4">
                  <div className="text-sm leading-relaxed text-text-primary">
                    {f.headline}
                  </div>
                  {f.examples.length > 0 && (
                    <div className="mt-2 space-y-1">
                      {f.examples.slice(0, 2).map((q, j) => (
                        <div
                          key={j}
                          className="border-l-2 border-border-subtle pl-2 text-xs italic text-text-muted"
                        >
                          &ldquo;{q}&rdquo;
                        </div>
                      ))}
                    </div>
                  )}
                  <div className="mt-3 text-xs text-text-primary">
                    <span className="text-text-faint">Try: </span>
                    {f.drill}
                  </div>
                </Card>
              ))}

            </section>
          ))}

          {report && report.volumeOnlyModes.length > 0 && (
            <p className="mb-6 text-[11px] leading-relaxed text-text-faint">
              {report.volumeOnlyModes.join(", ")} calls are counted below but
              produce no habits &mdash; that mode only reports what it observed,
              so it has no coaching rules to recur.
            </p>
          )}

          {report && (
            <CollapsibleSection title="The numbers behind this" preview="receipts">
              <div className="space-y-5">
                <div>
                  <div className="mb-1.5 text-[10px] uppercase tracking-[0.14em] text-text-faint">
                    Calls by type
                  </div>
                  {report.volumes.map((v) => (
                    <div key={v.mode} className="flex justify-between py-0.5 text-xs">
                      <span className="text-text-muted">{v.label}</span>
                      <span className="font-mono text-text-primary">{v.calls}</span>
                    </div>
                  ))}
                </div>

                {report.receipts.map((r) => (
                  <div key={r.mode}>
                    <div className="mb-1.5 text-[10px] uppercase tracking-[0.14em] text-text-faint">
                      {r.label} &mdash; what got flagged
                    </div>
                    {r.rules.map((rule) => (
                      <div key={rule.rule} className="flex justify-between py-0.5 text-xs">
                        <span className="truncate text-text-muted">{rule.rule}</span>
                        <span className="ml-3 shrink-0 font-mono text-text-primary">
                          {rule.calls} {rule.calls === 1 ? "call" : "calls"} · {rule.fires} flagged
                        </span>
                      </div>
                    ))}
                  </div>
                ))}
              </div>
            </CollapsibleSection>
          )}
        </motion.div>
      </div>
    </>
  );
}
