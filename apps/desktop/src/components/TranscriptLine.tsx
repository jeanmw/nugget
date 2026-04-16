import type { Speaker } from "@/lib/types";

interface TranscriptLineProps {
  speaker: Speaker;
  text: string;
  tStart: number;
  isFinal: boolean;
}

function formatTime(seconds: number): string {
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m}:${s.toString().padStart(2, "0")}`;
}

const speakerLabel: Record<Speaker, string> = {
  founder: "You",
  prospect: "Prospect",
  unknown: "—",
};

export default function TranscriptLine({
  speaker,
  text,
  tStart,
  isFinal,
}: TranscriptLineProps): JSX.Element {
  return (
    <div className="grid grid-cols-[72px_80px_1fr] gap-4 py-2">
      <span className="font-mono text-xs text-text-faint tabular-nums">
        {formatTime(tStart)}
      </span>
      <span className="text-xs uppercase tracking-[0.1em] text-text-muted">
        {speakerLabel[speaker]}
      </span>
      <span
        className={`text-sm leading-relaxed ${
          isFinal ? "text-text-primary" : "text-text-muted italic"
        }`}
      >
        {text}
      </span>
    </div>
  );
}
