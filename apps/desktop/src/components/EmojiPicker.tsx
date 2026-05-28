import { useEffect, useRef, useState } from "react";
import { motion, AnimatePresence } from "framer-motion";

interface EmojiPickerProps {
  value: string;
  onChange: (emoji: string) => void;
  /** Hex background tint applied to the trigger button so it matches
   *  the surrounding accent_color preview in ModeEditor. */
  tintColor?: string;
}

interface EmojiGroup {
  label: string;
  emojis: string[];
}

const GROUPS: EmojiGroup[] = [
  {
    label: "Common",
    emojis: ["🎯", "🔍", "💡", "⚡", "🔥", "✨", "⭐", "🌟", "🚀", "💫", "🧭", "🎲", "🪄", "🧩", "🔆", "💥"],
  },
  {
    label: "Money & commercial",
    emojis: ["💰", "💸", "💵", "💴", "💶", "💷", "🏦", "💼", "📈", "📉", "📊", "🪙", "💳", "🧾", "🤑", "🏷️", "🛒"],
  },
  {
    label: "People & roles",
    emojis: ["👤", "👥", "🧑‍💼", "👔", "🎤", "🗣️", "🤝", "🙋", "⚖️", "👩‍⚖️", "🧑‍🔬", "🧑‍🏫", "🧑‍⚕️", "👨‍💻", "👩‍💻", "🕵️", "🧑‍🚀", "🧑‍🍳", "💁", "🙇"],
  },
  {
    label: "Investigation",
    emojis: ["🔬", "🧪", "🧠", "📋", "📝", "📚", "📖", "🔖", "🗂️", "🗃️", "🔎", "🧐", "🕵️‍♀️", "🪧", "📐", "📌", "📎", "🗒️"],
  },
  {
    label: "Communication",
    emojis: ["💬", "📞", "📱", "📧", "✉️", "📢", "📣", "🗨️", "📩", "📬", "📨", "📭", "☎️", "📠", "🔔", "🗯️"],
  },
  {
    label: "Build & ship",
    emojis: ["🛠️", "🔧", "⚙️", "🧰", "🏗️", "⛏️", "🪛", "🔨", "🏃", "🎬", "🧱", "🪜", "🔩", "🪤", "📦", "🚧", "🏭", "🪚"],
  },
  {
    label: "Industry & domain",
    emojis: ["🏥", "⚕️", "🏛️", "🎓", "🏫", "🏢", "🏬", "🏭", "🚜", "🌾", "✈️", "🚗", "🛰️", "📡", "🔋", "🛢️", "💊", "🩺", "🧬", "🛡️"],
  },
  {
    label: "Tech & data",
    emojis: ["💻", "🖥️", "⌨️", "🖱️", "🤖", "🦾", "🛜", "🌐", "🗄️", "💾", "🧮", "🔌", "📟", "🕹️", "🔗", "⛓️"],
  },
  {
    label: "Nature & elements",
    emojis: ["🌱", "🌿", "🍃", "🌳", "🌊", "💧", "☀️", "🌙", "🌈", "⛰️", "🪨", "🌋", "❄️", "🐝", "🦋", "🦉"],
  },
  {
    label: "Time & process",
    emojis: ["⏱️", "⏳", "⌛", "🕰️", "📅", "📆", "🗓️", "🔁", "🔄", "➡️", "⤴️", "🔀", "🚦", "🏁", "🪃", "♻️"],
  },
  {
    label: "Faces & expressions",
    emojis: ["🙂", "😎", "🤔", "🤨", "😶", "😇", "🤓", "😅", "🫡", "🙃", "😬", "🤯", "🥳", "😤", "🫠", "😏"],
  },
  {
    label: "Symbols & quality",
    emojis: ["✅", "❌", "⚠️", "🟢", "🟡", "🔴", "🎖️", "🏆", "👍", "👎", "❤️", "💎", "⚜️", "🔱", "♟️", "🎗️", "❗", "❓"],
  },
];

export default function EmojiPicker({
  value,
  onChange,
  tintColor,
}: EmojiPickerProps): JSX.Element {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    function handleDocClick(e: MouseEvent): void {
      if (!rootRef.current?.contains(e.target as Node)) setOpen(false);
    }
    function handleKey(e: KeyboardEvent): void {
      if (e.key === "Escape") setOpen(false);
    }
    document.addEventListener("mousedown", handleDocClick);
    document.addEventListener("keydown", handleKey);
    return () => {
      document.removeEventListener("mousedown", handleDocClick);
      document.removeEventListener("keydown", handleKey);
    };
  }, [open]);

  function handlePick(emoji: string): void {
    onChange(emoji);
    setOpen(false);
  }

  return (
    <div ref={rootRef} className="relative">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        className="h-10 w-10 rounded-md border border-border-subtle bg-surface-1 text-center text-xl transition-colors hover:border-accent focus:border-accent focus:outline-none"
        style={tintColor ? { backgroundColor: `${tintColor}22` } : undefined}
        aria-label="Pick an emoji for this mode"
        aria-expanded={open}
      >
        {value || "🙂"}
      </button>

      <AnimatePresence>
        {open && (
          <motion.div
            initial={{ opacity: 0, y: -4, scale: 0.98 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: -4, scale: 0.98 }}
            transition={{ type: "spring", stiffness: 420, damping: 32 }}
            className="absolute left-0 top-full z-30 mt-2 w-72 rounded-lg border border-border-subtle bg-surface-1 p-3 shadow-xl shadow-black/40"
            role="dialog"
            aria-label="Emoji picker"
          >
            <div className="max-h-72 overflow-y-auto pr-1">
              {GROUPS.map((g) => (
                <div key={g.label} className="mb-3 last:mb-0">
                  <div className="mb-1.5 text-[10px] uppercase tracking-wider text-text-faint">
                    {g.label}
                  </div>
                  <div className="grid grid-cols-8 gap-1">
                    {g.emojis.map((e) => (
                      <button
                        key={e}
                        type="button"
                        onClick={() => handlePick(e)}
                        className={`flex h-7 w-7 items-center justify-center rounded text-base transition-colors hover:bg-surface-2 ${
                          e === value ? "bg-surface-2 ring-1 ring-accent" : ""
                        }`}
                        aria-label={`Pick ${e}`}
                      >
                        {e}
                      </button>
                    ))}
                  </div>
                </div>
              ))}
            </div>
            <div className="mt-2 border-t border-border-subtle pt-2">
              <input
                type="text"
                value={value}
                onChange={(e) => onChange(e.target.value)}
                placeholder="…or type one"
                maxLength={4}
                className="w-full rounded border border-border-subtle bg-surface-0 px-2 py-1 text-center text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
              />
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
