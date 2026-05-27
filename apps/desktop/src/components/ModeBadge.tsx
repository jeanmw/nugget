import { useEffect, useState } from "react";
import { getCustomMode } from "@/lib/ipc";
import type { BuiltinMode, CustomMode, SessionMode, SessionModeWire } from "@/lib/types";
import { sessionModeFromWire } from "@/lib/types";

/** Accepts either the discriminated SessionMode union or a raw wire-format
 *  string (what backend-derived rows like SessionSummary carry). For
 *  custom modes, the caller can pre-resolve and pass a CustomMode via
 *  `customMode` to skip the per-render fetch — otherwise the badge
 *  resolves it on demand and renders a neutral placeholder until it
 *  arrives. */
interface ModeBadgeProps {
  mode: SessionMode | SessionModeWire;
  customMode?: CustomMode | null;
  size?: "sm" | "md";
}

const BUILTIN_STYLE: Record<BuiltinMode, { bg: string; text: string; label: string }> = {
  discovery: { bg: "bg-teal-500/15", text: "text-teal-400", label: "Discovery" },
  sales: { bg: "bg-purple-500/15", text: "text-purple-400", label: "Sales" },
  fundraising: { bg: "bg-amber-500/15", text: "text-amber-400", label: "Fundraising" },
};

function normalize(mode: SessionMode | SessionModeWire): SessionMode {
  return typeof mode === "string" ? sessionModeFromWire(mode) : mode;
}

export default function ModeBadge({
  mode,
  customMode,
  size = "md",
}: ModeBadgeProps): JSX.Element {
  const sessionMode = normalize(mode);
  const sizeClass = size === "sm"
    ? "px-1.5 py-0.5 text-[9px]"
    : "px-2 py-0.5 text-[10px]";

  // For custom modes without a pre-resolved CustomMode object, fetch on
  // demand. Phase 0 has no global cache; Phase 1 will replace this with
  // a proper store. The placeholder render is short-lived (single IPC
  // round-trip) and falls back to the mode id if the fetch fails or the
  // mode no longer exists.
  const [resolved, setResolved] = useState<CustomMode | null>(customMode ?? null);
  useEffect(() => {
    if (sessionMode.kind !== "custom") return;
    if (customMode && customMode.id === sessionMode.id) {
      setResolved(customMode);
      return;
    }
    let cancelled = false;
    getCustomMode(sessionMode.id)
      .then((m) => {
        if (!cancelled) setResolved(m);
      })
      .catch(() => {
        if (!cancelled) setResolved(null);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionMode.kind, sessionMode.id, customMode]);

  if (sessionMode.kind === "builtin") {
    const style = BUILTIN_STYLE[sessionMode.id];
    return (
      <span
        className={`inline-flex items-center rounded-full font-medium uppercase tracking-wide ${style.bg} ${style.text} ${sizeClass}`}
      >
        {style.label}
      </span>
    );
  }

  // Custom mode: drive the chip color from accent_color, with the emoji
  // inline to disambiguate from built-ins at a glance.
  const accent = resolved?.accent_color;
  const label = resolved?.label ?? "Custom";
  const emoji = resolved?.emoji;
  const styleAttrs = accent
    ? { backgroundColor: `${accent}26`, color: accent }
    : undefined;

  return (
    <span
      className={`inline-flex items-center gap-1 rounded-full font-medium uppercase tracking-wide ${
        accent ? "" : "bg-surface-2 text-text-muted"
      } ${sizeClass}`}
      style={styleAttrs}
    >
      {emoji && <span aria-hidden="true">{emoji}</span>}
      <span>{label}</span>
    </span>
  );
}
