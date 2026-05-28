import { useState } from "react";
import Button from "@/components/Button";
import { ingestUrl } from "@/lib/ipc";
import type { IngestedUrl } from "@/lib/types";

interface UrlIngestionListProps {
  urls: IngestedUrl[];
  onChange: (next: IngestedUrl[]) => void;
  disabled?: boolean;
}

const MAX_URLS = 5;

export default function UrlIngestionList({
  urls,
  onChange,
  disabled,
}: UrlIngestionListProps): JSX.Element {
  const [draft, setDraft] = useState("");
  const [ingesting, setIngesting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});

  const atCap = urls.length >= MAX_URLS;

  async function handleAdd(): Promise<void> {
    const trimmed = draft.trim();
    if (!trimmed) return;
    if (atCap) {
      setError(`Up to ${MAX_URLS} reference URLs per mode.`);
      return;
    }
    if (urls.some((u) => u.url === trimmed)) {
      setError("That URL is already in the list.");
      return;
    }
    setError(null);
    setIngesting(true);
    try {
      const result = await ingestUrl(trimmed);
      onChange([...urls, result]);
      setDraft("");
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(`Couldn't ingest URL: ${msg}`);
    } finally {
      setIngesting(false);
    }
  }

  function handleRemove(url: string): void {
    onChange(urls.filter((u) => u.url !== url));
  }

  function toggleExpand(url: string): void {
    setExpanded((prev) => ({ ...prev, [url]: !prev[url] }));
  }

  return (
    <div>
      <label className="text-xs text-text-faint">
        Reference URLs <span className="text-text-faint">(optional)</span>
      </label>
      <p className="mt-0.5 text-[11px] text-text-faint">
        Blog posts, methodology docs, frameworks. Each one is summarized
        on the backend and fed to the compiler as additional context.
      </p>
      <div className="mt-2 flex gap-2">
        <input
          type="url"
          value={draft}
          onChange={(e) => {
            setDraft(e.target.value);
            if (error) setError(null);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              void handleAdd();
            }
          }}
          placeholder="https://…"
          disabled={disabled || ingesting || atCap}
          className="flex-1 rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none disabled:opacity-60"
        />
        <Button
          size="sm"
          variant="outline"
          onClick={() => void handleAdd()}
          disabled={disabled || ingesting || atCap || !draft.trim()}
        >
          {ingesting ? "Adding…" : "Add"}
        </Button>
      </div>
      {atCap && (
        <p className="mt-1 text-[11px] text-text-faint">
          Reached the {MAX_URLS}-URL limit. Remove one to add another.
        </p>
      )}
      {error && (
        <div className="mt-2 rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-xs text-red-300">
          {error}
        </div>
      )}

      {urls.length > 0 && (
        <ul className="mt-3 space-y-2">
          {urls.map((u) => {
            const isOpen = expanded[u.url] ?? false;
            return (
              <li
                key={u.url}
                className="rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-xs"
              >
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-sm text-text-primary">
                      {u.title || u.url}
                    </div>
                    <div className="truncate text-[11px] text-text-faint">
                      {u.url}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
                    <button
                      type="button"
                      onClick={() => toggleExpand(u.url)}
                      className="rounded px-2 py-1 text-[11px] text-text-faint hover:bg-surface-2 hover:text-text-primary"
                    >
                      {isOpen ? "Hide" : "Summary"}
                    </button>
                    <button
                      type="button"
                      onClick={() => handleRemove(u.url)}
                      disabled={disabled}
                      className="rounded px-2 py-1 text-[11px] text-text-faint hover:bg-surface-2 hover:text-text-primary disabled:opacity-40"
                    >
                      Remove
                    </button>
                  </div>
                </div>
                {isOpen && (
                  <div className="mt-2 border-t border-border-subtle pt-2 text-[12px] text-text-muted">
                    <p className="whitespace-pre-wrap">{u.summary}</p>
                    {u.key_concepts.length > 0 && (
                      <div className="mt-2 flex flex-wrap gap-1.5">
                        {u.key_concepts.map((c) => (
                          <span
                            key={c}
                            className="rounded-full border border-border-subtle px-2 py-0.5 text-[10px] text-text-faint"
                          >
                            {c}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
