import { useEffect, useState } from "react";
import { motion } from "framer-motion";
import { getCustomMode } from "@/lib/ipc";
import type { BuiltinMode, CustomMode, SessionMode } from "@/lib/types";

interface ModeConfirmBannerProps {
  mode: SessionMode;
  customMode?: CustomMode | null;
  onSwitchRequest: () => void;
  onDismiss: () => void;
}

const BUILTIN_STYLE: Record<BuiltinMode, { bg: string; text: string; emoji: string }> = {
  discovery: { bg: "bg-teal-500", text: "text-white", emoji: "🔍" },
  sales: { bg: "bg-purple-500", text: "text-white", emoji: "💼" },
  fundraising: { bg: "bg-amber-500", text: "text-gray-900", emoji: "💰" },
};

const BUILTIN_LABEL: Record<BuiltinMode, string> = {
  discovery: "DISCOVERY MODE",
  sales: "SALES MODE",
  fundraising: "FUNDRAISING MODE",
};

export default function ModeConfirmBanner({
  mode,
  customMode,
  onSwitchRequest,
  onDismiss,
}: ModeConfirmBannerProps): JSX.Element {
  // For custom modes, resolve label/emoji/accent from the CustomMode
  // object. Same pattern as ModeBadge — caller can pre-resolve, or we
  // fetch on demand.
  const [resolved, setResolved] = useState<CustomMode | null>(customMode ?? null);
  useEffect(() => {
    if (mode.kind !== "custom") return;
    if (customMode && customMode.id === mode.id) {
      setResolved(customMode);
      return;
    }
    let cancelled = false;
    getCustomMode(mode.id)
      .then((m) => {
        if (!cancelled) setResolved(m);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [mode, customMode]);

  let bg: string;
  let text: string;
  let emoji: string;
  let label: string;
  let inlineStyle: React.CSSProperties | undefined;

  if (mode.kind === "builtin") {
    const style = BUILTIN_STYLE[mode.id];
    bg = style.bg;
    text = style.text;
    emoji = style.emoji;
    label = BUILTIN_LABEL[mode.id];
    inlineStyle = undefined;
  } else {
    bg = "";
    text = "text-white";
    emoji = resolved?.emoji ?? "✨";
    label = (resolved?.label ?? "Custom").toUpperCase() + " MODE";
    inlineStyle = resolved?.accent_color
      ? { backgroundColor: resolved.accent_color }
      : { backgroundColor: "#475569" };
  }

  return (
    <motion.div
      initial={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: -8 }}
      transition={{ duration: 0.25 }}
      onClick={onDismiss}
      className={`sticky top-0 z-30 cursor-pointer ${bg}`}
      style={inlineStyle}
    >
      <div className="mx-auto flex max-w-6xl items-center justify-between gap-4 px-8 py-3">
        <div className={`flex items-center gap-2 ${text}`}>
          <span className="text-lg">{emoji}</span>
          <span className="text-sm font-bold tracking-wide">{label}</span>
        </div>
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            onSwitchRequest();
          }}
          className={`text-xs font-medium underline underline-offset-2 transition-opacity hover:opacity-80 ${text}`}
        >
          Wrong mode? Switch now
        </button>
      </div>
    </motion.div>
  );
}
