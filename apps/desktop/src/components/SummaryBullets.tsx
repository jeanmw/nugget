/** Render an audit `summary` string as a bullet list.
 *
 *  The audit prompts (discovery + sales) now ask the model to return
 *  `summary` as a markdown bullet list — one line per point, each
 *  starting with `- `. We parse that here and render `<ul>`.
 *
 *  If the model returns prose instead of bullets (older audits, or a
 *  prompt regression), the parser falls back to splitting on blank
 *  lines and treats each paragraph as its own bullet, so the audit
 *  always renders.
 */
function parseBullets(raw: string): string[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  const lines = trimmed.split(/\r?\n/);
  const bullets = lines
    .map((l) => l.trim())
    .filter(Boolean)
    .filter((l) => /^[-*•]\s+/.test(l))
    .map((l) => l.replace(/^[-*•]\s+/, "").trim())
    .filter(Boolean);
  if (bullets.length > 0) return bullets;
  // Fallback: no bullet markers detected. Split on blank lines so a
  // legacy prose summary still renders as separate points instead of a
  // wall of text. If there's only one paragraph, we keep it as a
  // single-item list.
  return trimmed
    .split(/\n\s*\n/)
    .map((p) => p.trim())
    .filter(Boolean);
}

export default function SummaryBullets({
  summary,
}: {
  summary: string;
}): JSX.Element | null {
  const bullets = parseBullets(summary);
  if (bullets.length === 0) return null;
  return (
    <ul className="mt-8 max-w-2xl space-y-3 text-lg leading-relaxed text-text-muted">
      {bullets.map((b, i) => (
        <li key={i} className="flex gap-3">
          <span
            aria-hidden="true"
            className="mt-[0.7em] h-1.5 w-1.5 flex-shrink-0 rounded-full bg-text-faint"
          />
          <span>{b}</span>
        </li>
      ))}
    </ul>
  );
}
