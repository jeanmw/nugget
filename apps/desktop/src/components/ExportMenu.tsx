import { useState } from "react";
import { Download } from "lucide-react";
import { save } from "@tauri-apps/plugin-dialog";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { copySessionExport, exportSession, type ExportFormat } from "@/lib/ipc";
import Button from "@/components/Button";
import type { SessionId } from "@/lib/types";

interface ExportMenuProps {
  sessionId: SessionId | null;
  /** Session title — used to seed the save dialog's default filename so
   *  users aren't always saving `transcript.md` into the same place. */
  sessionTitle: string | null;
  /** Audit-dependent options are disabled when no audit has been generated. */
  hasAudit: boolean;
  /** Ghost on the Audit page, primary-ish on Session review — same menu. */
  variant?: "primary" | "ghost" | "secondary";
}

type SaveEntry = {
  label: string;
  format: ExportFormat;
  ext: "md" | "txt" | "pdf";
  /** Content kind suffix appended to the slugified session title in the
   *  save-dialog default filename — e.g. `<title>-transcript.md`. */
  kind: "transcript" | "coaching" | "audit" | "session";
  requiresAudit: boolean;
};

/** Filesystem-safe slug derived from the session title. Collapses
 *  whitespace and punctuation to single dashes, strips leading/trailing
 *  dashes, truncates to 60 chars so macOS/Windows filename limits are
 *  safe. Falls back to `"session"` when the title is empty or slugifies
 *  to nothing. */
function slugifyTitle(title: string | null): string {
  if (!title) return "session";
  const slug = title
    .toLowerCase()
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "") // strip combining marks
    .replace(/[^a-z0-9\s_-]+/g, " ") // anything non-[a-z0-9 _-] becomes a space
    .trim()
    .replace(/[\s_-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 60);
  return slug.length === 0 ? "session" : slug;
}

type CopyEntry = {
  label: string;
  format: ExportFormat;
  requiresAudit: boolean;
};

const SAVE_ENTRIES: SaveEntry[] = [
  {
    label: "Transcript (markdown)",
    format: "transcript_md",
    ext: "md",
    kind: "transcript",
    requiresAudit: false,
  },
  {
    label: "Transcript (plain text)",
    format: "transcript_txt",
    ext: "txt",
    kind: "transcript",
    requiresAudit: false,
  },
  {
    label: "Transcript + coaching (markdown)",
    format: "transcript_coaching_md",
    ext: "md",
    kind: "coaching",
    requiresAudit: false,
  },
  {
    label: "Summary (markdown)",
    format: "audit_md",
    ext: "md",
    kind: "audit",
    requiresAudit: true,
  },
  {
    label: "Summary (PDF)",
    format: "audit_pdf",
    ext: "pdf",
    kind: "audit",
    requiresAudit: true,
  },
  {
    label: "Both combined (markdown)",
    format: "both_md",
    ext: "md",
    kind: "session",
    requiresAudit: true,
  },
];

const COPY_ENTRIES: CopyEntry[] = [
  { label: "Copy transcript", format: "transcript_md", requiresAudit: false },
  {
    label: "Copy transcript + coaching",
    format: "transcript_coaching_md",
    requiresAudit: false,
  },
  { label: "Copy summary", format: "audit_md", requiresAudit: true },
  { label: "Copy both combined", format: "both_md", requiresAudit: true },
];

const EXT_FILTER: Record<SaveEntry["ext"], { name: string; extensions: string[] }> = {
  md: { name: "Markdown", extensions: ["md"] },
  txt: { name: "Plain text", extensions: ["txt"] },
  pdf: { name: "PDF", extensions: ["pdf"] },
};

export default function ExportMenu({
  sessionId,
  sessionTitle,
  hasAudit,
  variant = "ghost",
}: ExportMenuProps): JSX.Element {
  const titleSlug = slugifyTitle(sessionTitle);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copiedLabel, setCopiedLabel] = useState<string | null>(null);

  async function handleSave(entry: SaveEntry): Promise<void> {
    if (!sessionId || busy) return;
    setError(null);
    setOpen(false);
    setBusy(true);
    try {
      const defaultName = `${titleSlug}-${entry.kind}.${entry.ext}`;
      const path = await save({
        defaultPath: defaultName,
        filters: [EXT_FILTER[entry.ext]],
      });
      if (!path) return; // user cancelled
      await exportSession(sessionId, entry.format, path);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function handleCopy(entry: CopyEntry): Promise<void> {
    if (!sessionId || busy) return;
    setError(null);
    setOpen(false);
    setBusy(true);
    try {
      const text = await copySessionExport(sessionId, entry.format);
      await writeText(text);
      setCopiedLabel(entry.label);
      setTimeout(() => setCopiedLabel(null), 2000);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  const disabled = !sessionId;
  const buttonVariant = variant === "primary" ? "primary" : variant;

  return (
    <div className="relative">
      <Button
        size="sm"
        variant={buttonVariant as "primary" | "ghost" | "secondary"}
        onClick={() => setOpen((v) => !v)}
        disabled={disabled || busy}
      >
        <Download size={14} />
        {busy ? "Downloading…" : copiedLabel ? "Copied ✓" : "Download"}
      </Button>

      {error && (
        <div
          className="absolute right-0 top-full z-50 mt-1 max-w-xs rounded-lg border border-signal-critical/30 bg-signal-critical/10 px-3 py-2 text-xs text-signal-critical shadow-xl"
          onClick={() => setError(null)}
        >
          {error}
        </div>
      )}

      {open && (
        <>
          {/* Subtle scrim — dims the transcript ~5% so the open menu
              reads as a distinct layer instead of blending into the
              content behind it. Also the click-away target. */}
          <div
            className="fixed inset-0 z-40 bg-black/5"
            onClick={() => setOpen(false)}
          />
          <div className="absolute right-0 top-full z-50 mt-1 min-w-[240px] overflow-hidden rounded-lg border border-border-subtle bg-surface-1 py-1 shadow-xl shadow-black/40">
            <div className="px-4 pb-1 pt-2 text-[10px] uppercase tracking-[0.14em] text-text-faint">
              Save to file
            </div>
            {SAVE_ENTRIES.map((entry) => {
              const isDisabled = entry.requiresAudit && !hasAudit;
              return (
                <button
                  key={entry.format + ":save:" + entry.ext}
                  type="button"
                  onClick={() => handleSave(entry)}
                  disabled={isDisabled}
                  title={isDisabled ? "Generate the audit first" : undefined}
                  className="block w-full px-4 py-2 text-left text-xs text-text-primary transition-colors hover:bg-surface-2 disabled:cursor-not-allowed disabled:text-text-faint disabled:hover:bg-transparent"
                >
                  {entry.label}
                </button>
              );
            })}

            <div className="mt-1 border-t border-border-subtle" />

            <div className="px-4 pb-1 pt-2 text-[10px] uppercase tracking-[0.14em] text-text-faint">
              Copy to clipboard
            </div>
            {COPY_ENTRIES.map((entry) => {
              const isDisabled = entry.requiresAudit && !hasAudit;
              return (
                <button
                  key={entry.format + ":copy"}
                  type="button"
                  onClick={() => handleCopy(entry)}
                  disabled={isDisabled}
                  title={isDisabled ? "Generate the audit first" : undefined}
                  className="block w-full px-4 py-2 text-left text-xs text-text-primary transition-colors hover:bg-surface-2 disabled:cursor-not-allowed disabled:text-text-faint disabled:hover:bg-transparent"
                >
                  {entry.label}
                </button>
              );
            })}
          </div>
        </>
      )}
    </div>
  );
}
