import { useEffect, useState } from "react";
import CollapsibleSection from "@/components/CollapsibleSection";
import Button from "@/components/Button";
import { listCustomModes, replaySessionNudges } from "@/lib/ipc";
import type { CustomMode, NudgeRow, SessionMode } from "@/lib/types";

/**
 * EXPERIMENTAL, intentionally-unobtrusive control on the review page only.
 * Lets the user re-run a custom coaching mode against THIS finished call's
 * stored transcript and see the nudges it would have fired live. Renders
 * nothing unless the user has at least one custom mode. Self-contained and
 * deletable: one import + one JSX usage in ReviewSession's Transcript tab.
 *
 * Not wired into the live session, home, or nav by design — this is a
 * validation affordance for dogfooding custom modes, not a shipped feature.
 */
interface ReplayPanelProps {
  sessionId: string;
}

export default function ReplayPanel({ sessionId }: ReplayPanelProps): JSX.Element | null {
  const [modes, setModes] = useState<CustomMode[]>([]);
  const [selectedId, setSelectedId] = useState<string>("");
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<NudgeRow[] | null>(null);

  useEffect(() => {
    let cancelled = false;
    listCustomModes()
      .then((m) => {
        if (cancelled) return;
        setModes(m);
        if (m.length > 0) setSelectedId((prev) => prev || m[0]!.id);
      })
      .catch((e) => {
        console.error("ReplayPanel: failed to list custom modes", e);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Invisible to users who haven't authored any custom mode.
  if (modes.length === 0) return null;

  const run = async (): Promise<void> => {
    if (!selectedId) return;
    setRunning(true);
    setError(null);
    setResult(null);
    const mode: SessionMode = { kind: "custom", id: selectedId };
    try {
      const nudges = await replaySessionNudges(sessionId, mode);
      setResult(nudges);
    } catch (e) {
      setError(String(e));
    } finally {
      setRunning(false);
    }
  };

  return (
    <CollapsibleSection
      title="Replay with another mode (experimental)"
      preview="dogfooding"
    >
      <div className="space-y-4">
        <p className="text-xs text-text-faint">
          Re-runs the selected coaching mode over this call&apos;s transcript and
          shows the nudges it would have fired. This makes one model call per
          coach tick, so it can take 10&ndash;60 seconds.
        </p>

        <div className="flex flex-wrap items-center gap-3">
          <select
            value={selectedId}
            onChange={(e) => setSelectedId(e.target.value)}
            disabled={running}
            className="h-8 rounded-md border border-border-subtle bg-surface-0 px-2 text-xs text-text-primary outline-none focus:ring-1 focus:ring-accent disabled:opacity-50"
            aria-label="Mode to replay"
          >
            {modes.map((m) => (
              <option key={m.id} value={m.id}>
                {m.emoji} {m.label}
              </option>
            ))}
          </select>
          <Button size="sm" variant="outline" onClick={() => void run()} disabled={running}>
            {running ? "Replaying…" : "Replay"}
          </Button>
        </div>

        {running && (
          <div className="flex items-center gap-2 text-xs text-text-faint">
            <span className="h-3 w-3 animate-spin rounded-full border-2 border-text-faint border-t-transparent" />
            Replaying… this runs the coach over the whole call.
          </div>
        )}

        {error && <p className="text-xs text-signal-error">{error}</p>}

        {result && !running && (
          <div className="space-y-3">
            {result.length === 0 ? (
              <p className="text-xs text-text-faint">
                This mode fired no nudges on this call.
              </p>
            ) : (
              <>
                <p className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                  {result.length} nudge{result.length === 1 ? "" : "s"} (not saved)
                </p>
                {result.map((nudge, i) => (
                  <div
                    key={i}
                    className={`flex items-start gap-3 rounded-xl border px-4 py-3 ${
                      nudge.severity === "suggestion" || nudge.severity === "info"
                        ? "border-accent/20 bg-accent/5"
                        : "border-signal-warn/20 bg-signal-warn/5"
                    }`}
                  >
                    <span className="text-xl leading-none">{nudge.emoji}</span>
                    <div className="flex-1">
                      {nudge.label && (
                        <span className="mb-0.5 block text-[10px] uppercase tracking-[0.14em] text-text-faint">
                          {nudge.label}
                        </span>
                      )}
                      <div
                        className={`text-sm font-medium ${
                          nudge.severity === "suggestion" || nudge.severity === "info"
                            ? "text-accent"
                            : "text-signal-warn"
                        }`}
                      >
                        {nudge.text}
                      </div>
                      {nudge.evidenceQuote && (
                        <p className="mt-1 text-xs italic text-text-muted">
                          &ldquo;{nudge.evidenceQuote}&rdquo;
                        </p>
                      )}
                      <p className="mt-1 text-[10px] text-text-faint">
                        {nudge.rule.replace(/_/g, " ")}
                        {nudge.tAnchor > 0 &&
                          ` · ${Math.floor(nudge.tAnchor / 60)}:${String(
                            Math.floor(nudge.tAnchor % 60),
                          ).padStart(2, "0")}`}
                      </p>
                    </div>
                  </div>
                ))}
              </>
            )}
          </div>
        )}
      </div>
    </CollapsibleSection>
  );
}
