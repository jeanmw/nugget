/** Tailwind class per discovery-score bucket — green up top, amber middle, red low. */
export function scoreTone(score: number): string {
  if (score >= 70) return "bg-signal-ok/15 text-signal-ok";
  if (score >= 45) return "bg-signal-warn/15 text-signal-warn";
  return "bg-signal-critical/15 text-signal-critical";
}

export function formatDuration(sec: number): string {
  if (sec <= 0) return "—";
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  if (h > 0)
    return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  return `${m}:${String(s).padStart(2, "0")}`;
}

export function formatDate(iso: string): string {
  try {
    return new Date(iso).toLocaleString(undefined, {
      year: "numeric",
      month: "short",
      day: "numeric",
      hour: "numeric",
      minute: "2-digit",
    });
  } catch {
    return iso;
  }
}
