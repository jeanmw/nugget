import { useState } from "react";
import type { DigestBullet, ReportDigestModel } from "@/lib/reportDigest";

/** One digest claim. The punchy line is the whole affordance: click it to
 *  reveal the commentary, which renders as bullets — never a paragraph. A
 *  bullet with no commentary stays inert rather than offering a toggle that
 *  opens onto nothing. */
function Bullet({
  bullet,
  tone,
}: {
  bullet: DigestBullet;
  tone: "win" | "miss";
}): JSX.Element {
  const [open, setOpen] = useState(false);
  const expandable = bullet.detail.length > 0;
  const dot = tone === "win" ? "bg-accent" : "bg-signal-warn";

  const line = (
    <span className="text-[15px] leading-snug text-text-primary">
      {bullet.text}
    </span>
  );

  return (
    <li className="grid grid-cols-[10px_1fr] gap-3">
      <span
        aria-hidden="true"
        className={`mt-[0.55em] h-1.5 w-1.5 rounded-full ${dot}`}
      />
      <div className="min-w-0">
        {expandable ? (
          <button
            type="button"
            onClick={() => setOpen((v) => !v)}
            aria-expanded={open}
            className="text-left transition-colors hover:text-text-primary"
          >
            {line}
          </button>
        ) : (
          line
        )}

        {bullet.quote && (
          <p className="mt-1 font-serif text-sm italic leading-snug text-text-muted">
            &ldquo;{bullet.quote}&rdquo;
          </p>
        )}

        {expandable && open && (
          <ul className="mt-2 flex flex-col gap-1.5 border-l border-border-subtle pl-3">
            {bullet.detail.map((d, i) => (
              <li key={i} className="text-[13px] leading-snug text-text-muted">
                {d}
              </li>
            ))}
          </ul>
        )}
      </div>
    </li>
  );
}

function Section({
  title,
  children,
}: {
  title: string;
  children: React.ReactNode;
}): JSX.Element {
  return (
    <section className="mt-10">
      <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
        {title}
      </div>
      {children}
    </section>
  );
}

/** The scannable top of the coaching report, identical across every mode.
 *  Carries no scores by construction — flex shares this component and must
 *  stay rubric-less. Stats live below, in each mode's Deeper report. */
export default function ReportDigest({
  digest,
}: {
  digest: ReportDigestModel;
}): JSX.Element {
  return (
    <div>
      <div className="text-xs uppercase tracking-[0.16em] text-text-faint">
        Big picture
      </div>
      <p className="mt-3 font-serif text-3xl leading-[1.15] tracking-tight text-text-primary">
        {digest.bigPicture}
      </p>

      {digest.wins.length > 0 && (
        <Section title="What you did well">
          <ul className="flex flex-col gap-4">
            {digest.wins.map((b, i) => (
              <Bullet key={i} bullet={b} tone="win" />
            ))}
          </ul>
        </Section>
      )}

      {digest.improvements.length > 0 && (
        <Section title="What to improve">
          <ul className="flex flex-col gap-4">
            {digest.improvements.map((b, i) => (
              <Bullet key={i} bullet={b} tone="miss" />
            ))}
          </ul>
        </Section>
      )}

      {digest.askNextTime.length > 0 && (
        <Section title="Ask next time">
          <ol className="flex flex-col gap-3">
            {digest.askNextTime.map((q, i) => (
              <li key={i} className="grid grid-cols-[1.5rem_1fr] gap-3">
                <span className="mt-0.5 font-serif text-sm tabular-nums text-text-faint">
                  {String(i + 1).padStart(2, "0")}
                </span>
                <div className="min-w-0">
                  <span className="text-[15px] leading-snug text-text-primary">
                    {q}
                  </span>
                  {i === 0 && (
                    <span className="ml-2 whitespace-nowrap rounded-full bg-accent/15 px-2 py-0.5 text-[10px] font-medium uppercase tracking-wide text-accent">
                      Start here
                    </span>
                  )}
                </div>
              </li>
            ))}
          </ol>
        </Section>
      )}
    </div>
  );
}
