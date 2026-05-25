/** Small "ⓘ" info icon with a hover/focus tooltip.
 *
 *  Pure Tailwind — no portal, no JS coordinate math. The tooltip is
 *  absolutely positioned relative to the trigger and shown on
 *  `group-hover` / `group-focus-within`. Suitable for short
 *  explanations next to a section header (e.g. acronym expansions).
 *  Position defaults to "top" but accepts "bottom" for headers near
 *  the top of the viewport where a top-anchored tooltip would clip.
 */
export default function InfoTooltip({
  label,
  text,
  position = "top",
}: {
  /** Aria label for the icon trigger. Usually the acronym you're explaining. */
  label: string;
  /** Tooltip body. Plain text; longer than ~120 chars will wrap. */
  text: string;
  position?: "top" | "bottom";
}): JSX.Element {
  const placement =
    position === "top"
      ? "bottom-full left-1/2 mb-2 -translate-x-1/2"
      : "top-full left-1/2 mt-2 -translate-x-1/2";
  return (
    <span className="group relative ml-1.5 inline-flex">
      <button
        type="button"
        aria-label={`About ${label}`}
        className="inline-flex h-3.5 w-3.5 items-center justify-center rounded-full border border-text-faint/40 text-[8px] font-bold leading-none text-text-faint transition-colors hover:border-text-muted hover:text-text-muted focus:outline-none focus:ring-1 focus:ring-accent/40"
        tabIndex={0}
      >
        i
      </button>
      <span
        role="tooltip"
        className={`pointer-events-none absolute z-10 w-64 rounded-md border border-border-subtle bg-surface-1 px-3 py-2 text-left text-xs font-normal normal-case leading-relaxed text-text-primary opacity-0 shadow-lg shadow-black/30 transition-opacity duration-150 tracking-normal group-hover:opacity-100 group-focus-within:opacity-100 ${placement}`}
      >
        {text}
      </span>
    </span>
  );
}
