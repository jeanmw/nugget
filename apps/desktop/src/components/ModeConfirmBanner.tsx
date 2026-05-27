import { motion } from "framer-motion";
import type { SessionMode } from "@/lib/types";

interface ModeConfirmBannerProps {
  mode: SessionMode;
  onSwitchRequest: () => void;
  onDismiss: () => void;
}

const BANNER_STYLE: Record<SessionMode, { bg: string; text: string; emoji: string }> = {
  discovery: { bg: "bg-teal-500", text: "text-white", emoji: "🔍" },
  sales: { bg: "bg-purple-500", text: "text-white", emoji: "💼" },
  fundraising: { bg: "bg-amber-500", text: "text-gray-900", emoji: "💰" },
};

const BANNER_LABEL: Record<SessionMode, string> = {
  discovery: "DISCOVERY MODE",
  sales: "SALES MODE",
  fundraising: "FUNDRAISING MODE",
};

export default function ModeConfirmBanner({
  mode,
  onSwitchRequest,
  onDismiss,
}: ModeConfirmBannerProps): JSX.Element {
  const style = BANNER_STYLE[mode];

  return (
    <motion.div
      initial={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: -8 }}
      transition={{ duration: 0.25 }}
      onClick={onDismiss}
      className={`sticky top-0 z-30 cursor-pointer ${style.bg}`}
    >
      <div className="mx-auto flex max-w-6xl items-center justify-between gap-4 px-8 py-3">
        <div className={`flex items-center gap-2 ${style.text}`}>
          <span className="text-lg">{style.emoji}</span>
          <span className="text-sm font-bold tracking-wide">
            {BANNER_LABEL[mode]}
          </span>
        </div>
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            onSwitchRequest();
          }}
          className={`text-xs font-medium underline underline-offset-2 transition-opacity hover:opacity-80 ${style.text}`}
        >
          Wrong mode? Switch now
        </button>
      </div>
    </motion.div>
  );
}
