import { toBullets } from "@/lib/bullets";

/** Render an audit prose field as bullets. Report v2 renders no field as a
 *  paragraph — see the format spec. Fields that have always been prose
 *  (investor read, rule notes, SPIN commentary) go through here so a
 *  paragraph can't reappear even when the model ignores the prompt's bullet
 *  instruction. */
export default function ProseBullets({
  text,
  className = "",
}: {
  text: string | null | undefined;
  className?: string;
}): JSX.Element | null {
  const bullets = toBullets(text ?? "");
  if (bullets.length === 0) return null;

  if (bullets.length === 1) {
    return (
      <p className={`text-sm leading-snug text-text-secondary ${className}`}>
        {bullets[0]}
      </p>
    );
  }

  return (
    <ul className={`flex flex-col gap-1.5 ${className}`}>
      {bullets.map((b, i) => (
        <li
          key={i}
          className="grid grid-cols-[8px_1fr] gap-2 text-sm leading-snug text-text-secondary"
        >
          <span
            aria-hidden="true"
            className="mt-[0.55em] h-1 w-1 rounded-full bg-text-faint"
          />
          <span>{b}</span>
        </li>
      ))}
    </ul>
  );
}
