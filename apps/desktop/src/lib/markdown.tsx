/** Tiny markdown renderer for ask-answer surfaces (the full-window
 *  GuidancePanel and the compact pill overlay share this).
 *
 *  The models hand back standard markdown (bold, dash lists, paragraphs
 *  separated by blank lines). We don't need full markdown — no links, no
 *  images, no headings — so a dependency like react-markdown is overkill.
 *  This covers the three shapes the prompts actually produce:
 *   - Paragraphs separated by blank lines
 *   - Dash-prefixed list items (sequential `- foo` lines become a <ul>)
 *   - `**bold**` and `*italic*` inline
 *  Everything else (raw text including `[mm:ss]` citations) passes
 *  through untouched.
 */
function renderInline(text: string, keyPrefix: string): React.ReactNode[] {
  // Split on **bold** and *italic* markers, preserving the markers.
  const parts = text.split(/(\*\*[^*]+?\*\*|\*[^*]+?\*)/g);
  return parts
    .filter((p) => p.length > 0)
    .map((part, i) => {
      const key = `${keyPrefix}-${i}`;
      if (part.startsWith("**") && part.endsWith("**")) {
        return (
          <strong key={key} className="font-semibold text-text-primary">
            {part.slice(2, -2)}
          </strong>
        );
      }
      if (part.startsWith("*") && part.endsWith("*") && part.length >= 3) {
        return <em key={key}>{part.slice(1, -1)}</em>;
      }
      return <span key={key}>{part}</span>;
    });
}

export function renderMarkdown(text: string): React.ReactNode[] {
  const blocks = text.trim().split(/\n\s*\n/);
  const nodes: React.ReactNode[] = [];
  blocks.forEach((block, blockIdx) => {
    const lines = block.split("\n");
    const isList = lines.every((l) => /^\s*[-*]\s+/.test(l));
    if (isList && lines.length > 0) {
      nodes.push(
        <ul key={`b-${blockIdx}`} className="my-1 list-disc space-y-1 pl-4">
          {lines.map((line, li) => (
            <li key={li}>
              {renderInline(
                line.replace(/^\s*[-*]\s+/, ""),
                `b-${blockIdx}-l-${li}`,
              )}
            </li>
          ))}
        </ul>,
      );
    } else {
      // Single newlines inside a paragraph become soft breaks.
      const withBreaks: React.ReactNode[] = [];
      lines.forEach((line, li) => {
        if (li > 0) withBreaks.push(<br key={`br-${blockIdx}-${li}`} />);
        withBreaks.push(...renderInline(line, `b-${blockIdx}-l-${li}`));
      });
      nodes.push(
        <p key={`b-${blockIdx}`} className="my-1 leading-relaxed">
          {withBreaks}
        </p>,
      );
    }
  });
  return nodes;
}
