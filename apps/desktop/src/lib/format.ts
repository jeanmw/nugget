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

/** Elapsed transcript time (`t_start` seconds) as `m:ss` / `h:mm:ss`.
 *  Deliberately elapsed rather than wall-clock: resumed sessions append with
 *  CONTINUOUS transcript time across the resume gap, so `started_at + t_start`
 *  would misstate wall time for everything after a resume. Distinct from
 *  `formatDuration`, which renders "—" for 0 — 0:00 is a real timestamp. */
export function formatTimestamp(sec: number): string {
  const total = Math.max(0, Math.floor(sec));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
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
