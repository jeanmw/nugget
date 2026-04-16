interface QuoteBlockProps {
  quote: string;
  attribution?: string;
  commentary?: string;
  kind?: "win" | "miss" | "neutral";
}

const kindStyles: Record<NonNullable<QuoteBlockProps["kind"]>, string> = {
  win: "border-l-signal-ok",
  miss: "border-l-signal-critical",
  neutral: "border-l-border-strong",
};

export default function QuoteBlock({
  quote,
  attribution,
  commentary,
  kind = "neutral",
}: QuoteBlockProps): JSX.Element {
  return (
    <figure className={`border-l-2 ${kindStyles[kind]} pl-6 py-2`}>
      <blockquote className="font-serif text-2xl leading-snug text-text-primary">
        &ldquo;{quote}&rdquo;
      </blockquote>
      {attribution ? (
        <figcaption className="mt-3 text-xs uppercase tracking-[0.12em] text-text-faint">
          {attribution}
        </figcaption>
      ) : null}
      {commentary ? (
        <p className="mt-4 text-sm leading-relaxed text-text-muted">
          {commentary}
        </p>
      ) : null}
    </figure>
  );
}
