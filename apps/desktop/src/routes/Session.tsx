import { useParams } from "react-router-dom";
import TranscriptLine from "@/components/TranscriptLine";
import { useSessionStore } from "@/state/sessionStore";

export default function Session(): JSX.Element {
  const { id } = useParams<{ id: string }>();
  const utterances = useSessionStore((s) => s.utterances);
  const elapsedSec = useSessionStore((s) => s.elapsedSec);

  return (
    <div className="min-h-screen bg-surface-0">
      <header className="sticky top-0 z-10 flex items-center justify-between border-b border-border-subtle bg-surface-0/80 px-8 py-4 backdrop-blur">
        <div className="flex items-center gap-3">
          <span className="rec-dot h-2 w-2 rounded-full bg-signal-critical" />
          <span className="text-sm text-text-primary">Recording</span>
          <span className="font-mono text-xs text-text-muted tabular-nums">
            {Math.floor(elapsedSec / 60)}:
            {(elapsedSec % 60).toString().padStart(2, "0")}
          </span>
        </div>
        <div className="text-xs uppercase tracking-[0.12em] text-text-faint">
          Session {id}
        </div>
      </header>
      <main className="mx-auto max-w-3xl px-8 py-10">
        {utterances.length === 0 ? (
          <p className="text-sm text-text-faint">
            Waiting for the first utterance…
          </p>
        ) : (
          <div className="flex flex-col divide-y divide-border-subtle">
            {utterances.map((u) => (
              <TranscriptLine
                key={u.id}
                speaker={u.speaker}
                text={u.text}
                tStart={u.tStart}
                isFinal={u.isFinal}
              />
            ))}
          </div>
        )}
      </main>
    </div>
  );
}
