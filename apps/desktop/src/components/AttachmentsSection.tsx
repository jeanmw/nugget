import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { AttachmentRow } from "@/lib/types";

export interface PendingFile {
  path: string;
  name: string;
}

interface AttachmentsSectionProps {
  savedAttachments: AttachmentRow[];
  onRemoveSavedAttachment: (id: number) => Promise<void>;
  pendingFiles: PendingFile[];
  onAddPendingFile: (file: PendingFile) => void;
  onRemovePendingFile: (path: string) => void;
  pendingUrls: string[];
  onAddPendingUrl: (url: string) => void;
  onRemovePendingUrl: (url: string) => void;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export default function AttachmentsSection({
  savedAttachments,
  onRemoveSavedAttachment,
  pendingFiles,
  onAddPendingFile,
  onRemovePendingFile,
  pendingUrls,
  onAddPendingUrl,
  onRemovePendingUrl,
}: AttachmentsSectionProps): JSX.Element {
  const [urlDraft, setUrlDraft] = useState("");
  const [urlError, setUrlError] = useState<string | null>(null);
  const [removingId, setRemovingId] = useState<number | null>(null);

  const savedFiles = savedAttachments.filter((a) => a.kind === "file");
  const savedUrls = savedAttachments.filter((a) => a.kind === "url");

  async function handleAddFile(): Promise<void> {
    const selected = await open({
      multiple: false,
      filters: [
        { name: "Documents", extensions: ["pdf", "txt"] },
        { name: "Images", extensions: ["png", "jpg", "jpeg"] },
      ],
    });
    if (!selected || Array.isArray(selected)) return;
    const name = selected.split(/[\\/]/).pop() ?? selected;
    onAddPendingFile({ path: selected, name });
  }

  function handleAddUrl(): void {
    const trimmed = urlDraft.trim();
    setUrlError(null);
    if (!trimmed.startsWith("http://") && !trimmed.startsWith("https://")) {
      setUrlError("Must start with http:// or https://");
      return;
    }
    onAddPendingUrl(trimmed);
    setUrlDraft("");
  }

  async function handleRemoveSaved(id: number): Promise<void> {
    setRemovingId(id);
    try {
      await onRemoveSavedAttachment(id);
    } finally {
      setRemovingId(null);
    }
  }

  return (
    <div className="space-y-3">
      {savedFiles.length > 0 && (
        <div className="space-y-1">
          {savedFiles.map((a) => (
            <div
              key={a.id}
              className="flex items-center gap-2 rounded-md border border-border-subtle bg-surface-1 px-3 py-1.5"
            >
              <svg
                xmlns="http://www.w3.org/2000/svg"
                viewBox="0 0 16 16"
                fill="currentColor"
                className="h-3.5 w-3.5 flex-shrink-0 text-text-faint"
              >
                <path d="M3 3.5A1.5 1.5 0 0 1 4.5 2h4.879a1.5 1.5 0 0 1 1.06.44l2.122 2.12A1.5 1.5 0 0 1 13 5.622V12.5a1.5 1.5 0 0 1-1.5 1.5h-7A1.5 1.5 0 0 1 3 12.5v-9Z" />
              </svg>
              <span className="min-w-0 flex-1 truncate text-xs text-text-primary">
                {a.name}
              </span>
              {a.sizeBytes > 0 && (
                <span className="flex-shrink-0 text-[10px] text-text-faint">
                  {formatBytes(a.sizeBytes)}
                </span>
              )}
              <button
                type="button"
                disabled={removingId === a.id}
                onClick={() => void handleRemoveSaved(a.id)}
                className="flex-shrink-0 rounded p-0.5 text-text-faint hover:bg-surface-2 hover:text-signal-error disabled:opacity-40"
                title="Remove"
              >
                &#x2715;
              </button>
            </div>
          ))}
        </div>
      )}

      {pendingFiles.length > 0 && (
        <div className="space-y-1">
          {pendingFiles.map((f) => (
            <div
              key={f.path}
              className="flex items-center gap-2 rounded-md border border-border-subtle bg-surface-1 px-3 py-1.5"
            >
              <svg
                xmlns="http://www.w3.org/2000/svg"
                viewBox="0 0 16 16"
                fill="currentColor"
                className="h-3.5 w-3.5 flex-shrink-0 text-text-faint"
              >
                <path d="M3 3.5A1.5 1.5 0 0 1 4.5 2h4.879a1.5 1.5 0 0 1 1.06.44l2.122 2.12A1.5 1.5 0 0 1 13 5.622V12.5a1.5 1.5 0 0 1-1.5 1.5h-7A1.5 1.5 0 0 1 3 12.5v-9Z" />
              </svg>
              <span className="min-w-0 flex-1 truncate text-xs text-text-primary">
                {f.name}
              </span>
              <button
                type="button"
                onClick={() => onRemovePendingFile(f.path)}
                className="flex-shrink-0 rounded p-0.5 text-text-faint hover:bg-surface-2 hover:text-signal-error"
                title="Remove"
              >
                &#x2715;
              </button>
            </div>
          ))}
        </div>
      )}

      {savedUrls.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {savedUrls.map((a) => (
            <div
              key={a.id}
              className="flex max-w-full items-center gap-1 rounded-full border border-border-subtle bg-surface-1 pl-3 pr-1.5 py-1 text-xs"
            >
              <span
                className="min-w-0 truncate text-text-primary"
                style={{ maxWidth: "240px" }}
              >
                {a.url}
              </span>
              <button
                type="button"
                disabled={removingId === a.id}
                onClick={() => void handleRemoveSaved(a.id)}
                className="ml-1 flex-shrink-0 rounded-full p-0.5 text-text-faint hover:bg-surface-2 hover:text-signal-error disabled:opacity-40"
                title="Remove"
              >
                &#x2715;
              </button>
            </div>
          ))}
        </div>
      )}

      {pendingUrls.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {pendingUrls.map((u) => (
            <div
              key={u}
              className="flex max-w-full items-center gap-1 rounded-full border border-border-subtle bg-surface-1 pl-3 pr-1.5 py-1 text-xs"
            >
              <span
                className="min-w-0 truncate text-text-primary"
                style={{ maxWidth: "240px" }}
              >
                {u}
              </span>
              <button
                type="button"
                onClick={() => onRemovePendingUrl(u)}
                className="flex-shrink-0 rounded-full p-0.5 text-text-faint hover:bg-surface-2 hover:text-signal-error"
                title="Remove"
              >
                &#x2715;
              </button>
            </div>
          ))}
        </div>
      )}

      <button
        type="button"
        onClick={() => void handleAddFile()}
        className="text-[11px] text-text-muted transition-colors hover:text-text-primary"
      >
        + Attach file (PDF, image, text)
      </button>

      <div className="flex items-center gap-2">
        <input
          type="url"
          value={urlDraft}
          onChange={(e) => {
            setUrlDraft(e.target.value);
            setUrlError(null);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              handleAddUrl();
            }
          }}
          placeholder="https://…"
          className="flex-1 rounded-md border border-border-subtle bg-surface-1 px-3 py-1.5 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
        />
        <button
          type="button"
          onClick={handleAddUrl}
          disabled={!urlDraft.trim()}
          className="rounded-md border border-border-subtle bg-surface-1 px-3 py-1.5 text-[11px] text-text-muted transition-colors hover:bg-surface-2 hover:text-text-primary disabled:opacity-40"
        >
          + Add link
        </button>
      </div>
      {urlError && (
        <p className="text-[11px] text-signal-error">{urlError}</p>
      )}
    </div>
  );
}
