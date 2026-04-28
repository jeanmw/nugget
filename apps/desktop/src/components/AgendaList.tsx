interface AgendaListProps {
  questions: string[];
}

/** Read-only numbered list of agenda questions. No covered/uncovered state —
 *  that tracking is for in-call use only and is noise in the post-call view. */
export default function AgendaList({ questions }: AgendaListProps): JSX.Element {
  return (
    <ol className="space-y-2">
      {questions.map((q, i) => (
        <li key={i} className="flex gap-2.5 text-sm text-text-primary">
          <span className="mt-px flex-shrink-0 text-[10px] font-medium text-text-faint">
            {i + 1}.
          </span>
          <span className="leading-snug">{q}</span>
        </li>
      ))}
    </ol>
  );
}
