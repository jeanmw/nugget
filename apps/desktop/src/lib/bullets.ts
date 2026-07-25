/** Normalize any audit text field into bullets.
 *
 *  Report v2 renders no field as a paragraph — see
 *  `docs/superpowers/specs/2026-07-24-coaching-report-format-design.md`. The
 *  audit prompts ask for markdown bullet lists, but older stored audits (and
 *  fields like `highlights[].commentary`, which has always been prose) arrive
 *  as paragraphs. Sentence-splitting the unmarked case is what stops a prompt
 *  regression or a legacy audit from reintroducing a wall of text: there is
 *  deliberately no code path that returns prose unsplit.
 */

const MARKER = /^[-*•]\s+/;

/** Split after terminal punctuation when the next sentence clearly starts — an
 *  opening quote/bracket or a capital. Requires the punctuation to sit
 *  immediately before the whitespace, so a period inside a closing quote
 *  (`…cut Z by 40%.'`) does not split the surrounding sentence apart. */
const SENTENCE_BOUNDARY = /(?<=[.!?])\s+(?=[A-Z"“'(])/;

export function toBullets(raw: string): string[] {
  const trimmed = raw?.trim() ?? "";
  if (!trimmed) return [];

  const lines = trimmed.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);

  const marked = lines
    .filter((l) => MARKER.test(l))
    .map((l) => l.replace(MARKER, "").trim())
    .filter(Boolean);
  if (marked.length > 0) return marked;

  return trimmed
    .split(SENTENCE_BOUNDARY)
    .map((s) => s.trim())
    .filter(Boolean);
}
