import { useState } from "react";
import { motion, AnimatePresence } from "framer-motion";

interface CollapsibleSectionProps {
  title: string;
  preview: string;
  defaultExpanded?: boolean;
  /** Controlled open state. When provided, onToggle must also be provided. */
  isOpen?: boolean;
  onToggle?: () => void;
  children: React.ReactNode;
}

/** Collapsible section with a ~36px header row: title left, preview + chevron right.
 *  Can be used in uncontrolled (defaultExpanded) or controlled (isOpen/onToggle) mode. */
export default function CollapsibleSection({
  title,
  preview,
  defaultExpanded = false,
  isOpen: controlledOpen,
  onToggle: controlledToggle,
  children,
}: CollapsibleSectionProps): JSX.Element {
  const [internalOpen, setInternalOpen] = useState(defaultExpanded);

  const isControlled = controlledOpen !== undefined;
  const open = isControlled ? controlledOpen : internalOpen;
  const toggle = isControlled
    ? controlledToggle ?? (() => {})
    : () => setInternalOpen((v) => !v);

  return (
    <div className="rounded-lg border border-border-subtle">
      <button
        type="button"
        onClick={toggle}
        className="flex h-9 w-full items-center justify-between gap-4 px-5 text-left"
      >
        <span className="text-sm font-medium text-text-primary">{title}</span>
        <div className="flex flex-shrink-0 items-center gap-3">
          <span className="text-xs text-text-faint">{preview}</span>
          <svg
            className={`h-4 w-4 flex-shrink-0 text-text-faint transition-transform duration-200 ${
              open ? "rotate-180" : ""
            }`}
            fill="none"
            viewBox="0 0 24 24"
            stroke="currentColor"
            strokeWidth={2}
          >
            <path strokeLinecap="round" strokeLinejoin="round" d="M19 9l-7 7-7-7" />
          </svg>
        </div>
      </button>
      <AnimatePresence initial={false}>
        {open && (
          <motion.div
            initial={{ height: 0, opacity: 0 }}
            animate={{ height: "auto", opacity: 1 }}
            exit={{ height: 0, opacity: 0 }}
            transition={{ duration: 0.2, ease: "easeInOut" }}
            className="overflow-hidden"
          >
            <div className="border-t border-border-subtle px-5 py-4">{children}</div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
