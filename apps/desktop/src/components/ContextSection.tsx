import { useState } from "react";
import { motion, AnimatePresence } from "framer-motion";
import { open } from "@tauri-apps/plugin-dialog";
import type { AttachmentRow } from "@/lib/types";

export interface PendingFile {
  path: string;
  name: string;
}

interface ContextSectionProps {
  label: string;
  helperText?: string;
  notesPlaceholder?: string;

  notes: string;
  onNotesChange: (v: string) => void;

  /** Attachments already persisted to DB (edit mode). */
  savedAttachments: AttachmentRow[];
  onRemoveSavedAttachment: (id: number) => Promise<void>;

  /** File paths picked but not yet written to DB (create mode). */
  pendingFiles: PendingFile[];
  onAddPendingFile: (file: PendingFile) => void;
  onRemovePendingFile: (path: string) => void;

  /** URLs not yet written to DB (create mode). Already-saved URLs live in savedAttachments. */
  pendingUrls: string[];
  onAddPendingUrl: (url: string) => void;
  onRemovePendingUrl: (url: string) => void;

  expanded: boolean;
  onToggle: () => void;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function buildCountText(
  savedAttachments: AttachmentRow[],
  pendingFiles: PendingFile[],
  pendingUrls: string[],
  notes: string,
): string | null {
  const savedFiles = savedAttachments.filter((a) => a.kind === "file").length;
  const savedUrls = savedAttachments.filter((a) => a.kind === "url").length;
  const totalFiles = savedFiles + pendingFiles.length;
  const totalUrls = savedUrls + pendingUrls.length;

  const parts: string[] = [];
  if (totalFiles > 0) parts.push(`${totalFiles} ${totalFiles === 1 ? "file" : "files"}`);
  if (totalUrls > 0) parts.push(`${totalUrls} ${totalUrls === 1 ? "link" : "links"}`);
  // Notes alone don't show a count — only attachments do
  if (parts.length === 0 && notes.trim().length > 0) return "notes added";
  return parts.length > 0 ? parts.join(", ") : null;
}

export default function ContextSection({
  label,
  helperText,
  notesPlaceholder = "Notes…",
  notes,
  onNotesChange,
  savedAttachments,
  onRemoveSavedAttachment,
  pendingFiles,
  onAddPendingFile,
  onRemovePendingFile,
  pendingUrls,
  onAddPendingUrl,
  onRemovePendingUrl,
  expanded,
  onToggle,
}: ContextSectionProps): JSX.Element {
  const [urlDraft, setUrlDraft] = useState("");
  const [urlError, setUrlError] = useState<string | null>(null);
  const [removingId, setRemovingId] = useState<number | null>(null);

  const savedFiles = savedAttachments.filter((a) => a.kind === "file");
  const savedUrls = savedAttachments.filter((a) => a.kind === "url");
  const countText = buildCountText(savedAttachments, pendingFiles, pendingUrls, notes);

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
    <div className="mt-6">
      {/* Header — ~40px tall, subtle bg, chevron on right, count badge */}
      <button
        type="button"
        onClick={onToggle}
        className="flex w-full items-center justify-between rounded-lg border border-border-subtle bg-surface-1 px-4 py-2.5 text-left transition-colors hover:bg-surface-2"
        style={{ minHeight: "40px" }}
      >
        <div className="flex items-center gap-2">
          <span className="text-[11px] font-semibold uppercase tracking-[0.14em] text-text-primary">
            {label}
          </span>
          {countText && (
            <span className="text-[11px] text-text-faint">· {countText}</span>
          )}
        </div>
        <svg
          xmlns="http://www.w3.org/2000/svg"
          viewBox="0 0 16 16"
          fill="currentColor"
          className={`h-3.5 w-3.5 flex-shrink-0 text-text-faint transition-transform duration-150 ${
            expanded ? "rotate-90" : ""
          }`}
        >
          <path
            fillRule="evenodd"
            d="M6.22 4.22a.75.75 0 0 1 1.06 0l3.25 3.25a.75.75 0 0 1 0 1.06l-3.25 3.25a.75.75 0 0 1-1.06-1.06L8.94 8 6.22 5.28a.75.75 0 0 1 0-1.06Z"
            clipRule="evenodd"
          />
        </svg>
      </button>

      <AnimatePresence initial={false}>
        {expanded && (
          <motion.div
            key="body"
            initial={{ opacity: 0, height: 0 }}
            animate={{ opacity: 1, height: "auto" }}
            exit={{ opacity: 0, height: 0 }}
            transition={{ duration: 0.15 }}
            className="overflow-hidden"
          >
            <div className="mt-2 space-y-3">
              {/* Notes */}
              <textarea
                value={notes}
                onChange={(e) => onNotesChange(e.target.value)}
                placeholder={notesPlaceholder}
                rows={3}
                className="w-full resize-none rounded-md border border-border-subtle bg-surface-1 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
              />

              {helperText && (
                <p className="text-[11px] leading-relaxed text-text-faint">
                  {helperText}
                </p>
              )}

              {/* Saved files */}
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

              {/* Pending files (create mode) */}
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
                      <span className="flex-shrink-0 rounded bg-accent/10 px-1.5 py-0.5 text-[10px] text-accent">
                        pending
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

              {/* Saved URLs */}
              {savedUrls.length > 0 && (
                <div className="flex flex-wrap gap-1.5">
                  {savedUrls.map((a) => (
                    <div
                      key={a.id}
                      className="flex max-w-full items-center gap-1 rounded-full border border-border-subtle bg-surface-1 pl-3 pr-1.5 py-1 text-xs"
                    >
                      <span className="min-w-0 truncate text-text-primary" style={{ maxWidth: "240px" }}>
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

              {/* Pending URLs */}
              {pendingUrls.length > 0 && (
                <div className="flex flex-wrap gap-1.5">
                  {pendingUrls.map((u) => (
                    <div
                      key={u}
                      className="flex max-w-full items-center gap-1 rounded-full border border-accent/30 bg-accent/5 pl-3 pr-1.5 py-1 text-xs"
                    >
                      <span className="min-w-0 truncate text-text-primary" style={{ maxWidth: "240px" }}>
                        {u}
                      </span>
                      <span className="mx-1 flex-shrink-0 text-[10px] text-accent">pending</span>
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

              {/* Add file button */}
              <button
                type="button"
                onClick={() => void handleAddFile()}
                className="text-[11px] text-text-muted transition-colors hover:text-text-primary"
              >
                + Attach file (PDF, image, text)
              </button>

              {/* URL input */}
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
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
