import type { SessionMode } from "@/lib/types";

interface ModeBadgeProps {
  mode: SessionMode;
  size?: "sm" | "md";
}

const MODE_STYLE: Record<SessionMode, { bg: string; text: string; label: string }> = {
  discovery: { bg: "bg-teal-500/15", text: "text-teal-400", label: "Discovery" },
  sales: { bg: "bg-purple-500/15", text: "text-purple-400", label: "Sales" },
  fundraising: { bg: "bg-amber-500/15", text: "text-amber-400", label: "Fundraising" },
};

export default function ModeBadge({ mode, size = "md" }: ModeBadgeProps): JSX.Element {
  const style = MODE_STYLE[mode];
  const sizeClass = size === "sm"
    ? "px-1.5 py-0.5 text-[9px]"
    : "px-2 py-0.5 text-[10px]";

  return (
    <span
      className={`inline-flex items-center rounded-full font-medium uppercase tracking-wide ${style.bg} ${style.text} ${sizeClass}`}
    >
      {style.label}
    </span>
  );
}
