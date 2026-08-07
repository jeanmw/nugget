import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { motion, AnimatePresence } from "framer-motion";
import { listCustomModes, listPlannedSessions } from "@/lib/ipc";
import type { CustomMode, PlannedSessionSummary, SessionMode } from "@/lib/types";
import {
  DISCOVERY_MODE,
  FUNDRAISING_MODE,
  GENERAL_MODE,
  SALES_MODE,
  sessionModeEquals,
  sessionModeFromWire,
} from "@/lib/types";

/** Optional pre-call context typed straight into the picker. `notes` feeds
 *  the live context summary; `company` keys cross-call context. */
export interface PreCallContextValue {
  notes: string;
  company: string;
}

/** What the founder chose. `planId` set means they picked a saved plan
 *  rather than a bare mode — the plan carries its own mode, so `mode` is
 *  the plan's and callers should not treat it as an independent choice.
 *  Feed this to `startCallFromPicker` rather than branching at each site. */
export interface PickerSelection {
  mode: SessionMode;
  context?: PreCallContextValue;
  planId?: string;
}

interface ModePickerModalProps {
  open: boolean;
  onSelect: (selection: PickerSelection) => void;
  onCancel: () => void;
  currentMode?: SessionMode | null;
  meetingTitle?: string | null;
  starting?: boolean;
  /** Prefill for the collapsed context section (e.g. notes saved against an
   *  upcoming event). Non-empty prefill auto-expands the section. */
  initialNotes?: string | null;
  initialCompany?: string | null;
  /** Whether picking will START a call. False when the picker is only
   *  swapping the coach on an already-running session (LiveSession's mode
   *  banner) — a plan can't be adopted mid-call, since its context and
   *  agenda belong to a session row that isn't the one recording. */
  offerSavedPlans?: boolean;
}

interface ModeOption {
  mode: SessionMode;
  emoji: string;
  title: string;
  subtitle: string;
  /** Tailwind border-l class for built-ins; for custom modes we use an
   *  inline style with the accent color (see render below). */
  accent: string;
  /** Tailwind hover-bg class; for custom modes we use a generic hover. */
  hoverBg: string;
  disabled: boolean;
  /** Inline border-color for custom modes (accent_color). */
  inlineAccent?: string;
}

const BUILTIN_OPTIONS: ModeOption[] = [
  {
    mode: DISCOVERY_MODE,
    emoji: "🔍",
    title: "Discovery call",
    subtitle: "Customer research",
    accent: "border-l-teal-500",
    hoverBg: "hover:bg-teal-500/10",
    disabled: false,
  },
  {
    mode: SALES_MODE,
    emoji: "💼",
    title: "Sales call",
    subtitle: "Commercial conversation",
    accent: "border-l-purple-500",
    hoverBg: "hover:bg-purple-500/10",
    disabled: false,
  },
  {
    mode: FUNDRAISING_MODE,
    emoji: "💰",
    title: "Fundraising pitch",
    subtitle: "Investor pitch",
    accent: "border-l-amber-500",
    hoverBg: "hover:bg-amber-500/10",
    disabled: false,
  },
  {
    mode: GENERAL_MODE,
    emoji: "🎧",
    title: "Auto-detect",
    subtitle: "Detects the call type and switches coaches — neutral observations until then",
    accent: "border-l-slate-500",
    hoverBg: "hover:bg-slate-500/10",
    disabled: false,
  },
];

function customModeToOption(m: CustomMode): ModeOption {
  return {
    mode: { kind: "custom", id: m.id },
    emoji: m.emoji,
    title: m.label,
    subtitle: m.one_liner,
    accent: "border-l-2", // we'll override the color via inlineAccent
    hoverBg: "hover:bg-surface-2",
    disabled: false,
    inlineAccent: m.accent_color,
  };
}

export default function ModePickerModal({
  open,
  onSelect,
  onCancel,
  currentMode,
  meetingTitle,
  starting,
  initialNotes,
  initialCompany,
  offerSavedPlans = true,
}: ModePickerModalProps): JSX.Element | null {
  const navigate = useNavigate();
  const [customModes, setCustomModes] = useState<CustomMode[]>([]);
  const [plans, setPlans] = useState<PlannedSessionSummary[]>([]);
  const [contextOpen, setContextOpen] = useState(false);
  const [notes, setNotes] = useState("");
  const [company, setCompany] = useState("");
  const cardRefs = useRef<(HTMLButtonElement | null)[]>([]);

  // Refresh custom modes whenever the picker opens. Phase 0 has no
  // global store; this is the cheapest "stay current" path and the
  // picker doesn't open often enough for the extra IPC to matter.
  useEffect(() => {
    if (!open) return;
    listCustomModes()
      .then(setCustomModes)
      .catch(() => setCustomModes([]));
  }, [open]);

  // Saved plans, same just-in-time fetch. Listing them here is what makes a
  // plan reachable from the meeting toast, the calendar toast, and Home —
  // before this, a plan's context only reached the coach if you started it
  // from its own card, and the call you actually recorded got none of it.
  useEffect(() => {
    if (!open || !offerSavedPlans) return;
    listPlannedSessions()
      .then(setPlans)
      .catch(() => setPlans([]));
  }, [open, offerSavedPlans]);

  // Re-seed the context fields each open: saved event-prep notes prefill and
  // auto-expand so the founder can tweak them right before the call.
  useEffect(() => {
    if (!open) return;
    const n = initialNotes ?? "";
    const c = initialCompany ?? "";
    setNotes(n);
    setCompany(c);
    setContextOpen(Boolean(n.trim() || c.trim()));
  }, [open, initialNotes, initialCompany]);

  function contextValue(): PreCallContextValue | undefined {
    if (!notes.trim() && !company.trim()) return undefined;
    return { notes, company };
  }

  /** What a plan brings to the coach, as a one-line summary. Only counts
   *  what actually reaches a prompt: agenda questions, context notes, and
   *  attachments (attachment count isn't in the summary row, so notes cover
   *  the "there's prep here" signal). */
  function planSummary(p: PlannedSessionSummary): string {
    const parts: string[] = [];
    if (p.callPlan.length > 0) {
      parts.push(`${p.callPlan.length} question${p.callPlan.length === 1 ? "" : "s"}`);
    }
    if (p.prospectContext?.trim() || p.callContext?.trim()) parts.push("notes");
    if (p.plannedDurationSec && p.plannedDurationSec > 0) {
      parts.push(`${Math.round(p.plannedDurationSec / 60)} min`);
    }
    return parts.length > 0 ? parts.join(" · ") : "No prep yet";
  }

  const allOptions: ModeOption[] = [
    ...BUILTIN_OPTIONS,
    ...customModes.map(customModeToOption),
  ];

  useEffect(() => {
    if (!open) return;
    const firstEnabled = allOptions.findIndex((o) => !o.disabled);
    requestAnimationFrame(() => cardRefs.current[firstEnabled]?.focus());
    // Re-run when the picker opens or when custom modes load in.
  }, [open, customModes.length]);

  function handleKeyDown(e: React.KeyboardEvent, idx: number): void {
    const enabledIndices = allOptions.reduce<number[]>((acc, o, i) => {
      if (!o.disabled) acc.push(i);
      return acc;
    }, []);
    const currentPos = enabledIndices.indexOf(idx);
    if (currentPos < 0) return;

    if (e.key === "ArrowDown" || e.key === "ArrowRight") {
      e.preventDefault();
      const target = enabledIndices[(currentPos + 1) % enabledIndices.length]!;
      cardRefs.current[target]?.focus();
    } else if (e.key === "ArrowUp" || e.key === "ArrowLeft") {
      e.preventDefault();
      const target = enabledIndices[(currentPos - 1 + enabledIndices.length) % enabledIndices.length]!;
      cardRefs.current[target]?.focus();
    } else if (e.key === "Escape") {
      e.preventDefault();
      onCancel();
    }
  }

  function handleCreateNew(): void {
    onCancel();
    navigate("/modes");
  }

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.15 }}
          className="fixed inset-0 z-[60] flex items-center justify-center bg-black/60 backdrop-blur-sm p-4"
          onClick={onCancel}
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.97, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.98, y: 4 }}
            transition={{ type: "spring", stiffness: 380, damping: 32 }}
            className="flex max-h-[85vh] w-full max-w-sm flex-col rounded-2xl border border-border-subtle bg-surface-1 shadow-2xl shadow-black/40"
            onClick={(e) => e.stopPropagation()}
            role="dialog"
            aria-modal="true"
            aria-label="Choose session mode"
          >
            <div className="px-6 pt-5 pb-4">
              <h2 className="font-serif text-xl text-text-primary">
                Start a session
              </h2>
              {meetingTitle ? (
                <p className="mt-1 truncate text-xs text-text-faint">
                  &ldquo;{meetingTitle}&rdquo;
                </p>
              ) : (
                <p className="mt-1 text-xs text-text-faint">
                  Choose a coaching mode for this call.
                </p>
              )}
            </div>

            <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-6 pb-5">
              {/* Saved plans first: picking one reuses that planned session,
                  so its agenda + notes + attachments are what the coach runs
                  against. Its own mode comes with it — that's why these sit
                  above the mode cards rather than beside them. */}
              {plans.length > 0 && (
                <div className="mb-4">
                  <div className="mb-2 text-[11px] uppercase tracking-wider text-text-faint">
                    Start from a saved plan
                  </div>
                  <div className="flex flex-col gap-1.5">
                    {plans.map((p) => (
                      <button
                        key={p.id}
                        type="button"
                        disabled={starting}
                        onClick={() =>
                          onSelect({
                            mode: sessionModeFromWire(p.mode),
                            context: contextValue(),
                            planId: p.id,
                          })
                        }
                        className="flex w-full items-center gap-3 rounded-lg border border-accent/30 bg-accent/5 px-4 py-2.5 text-left transition-colors hover:bg-accent/10 focus:outline-none focus:ring-2 focus:ring-accent/50 disabled:cursor-not-allowed disabled:opacity-40"
                      >
                        <span className="text-base" aria-hidden="true">
                          📋
                        </span>
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-sm font-medium text-text-primary">
                            {p.title}
                          </div>
                          <div className="truncate text-[11px] text-text-faint">
                            {planSummary(p)}
                          </div>
                        </div>
                      </button>
                    ))}
                  </div>
                  <div className="mt-3 text-[11px] uppercase tracking-wider text-text-faint">
                    Or pick a mode
                  </div>
                </div>
              )}

              <div className="flex flex-col gap-2" role="listbox">
                {allOptions.map((opt, idx) => {
                  const isCurrent = currentMode
                    ? sessionModeEquals(currentMode, opt.mode)
                    : false;
                  // For custom modes, drive the left-border color via
                  // inline style — Tailwind can't enumerate runtime hex.
                  const inlineBorder = opt.inlineAccent
                    ? { borderLeftColor: opt.inlineAccent }
                    : undefined;
                  return (
                    <button
                      key={`${opt.mode.kind}:${opt.mode.id}`}
                      ref={(el) => { cardRefs.current[idx] = el; }}
                      type="button"
                      role="option"
                      aria-selected={isCurrent}
                      disabled={opt.disabled || starting}
                      onClick={() => onSelect({ mode: opt.mode, context: contextValue() })}
                      onKeyDown={(e) => handleKeyDown(e, idx)}
                      style={inlineBorder}
                      className={`flex w-full items-center gap-3 rounded-lg border border-l-2 px-4 py-3 text-left transition-colors focus:outline-none focus:ring-2 focus:ring-accent/50 ${
                        opt.disabled
                          ? "cursor-not-allowed border-border-subtle/50 opacity-40"
                          : `border-border-subtle ${opt.accent} ${opt.hoverBg} cursor-pointer`
                      } ${isCurrent ? "ring-2 ring-accent/40" : ""}`}
                    >
                      <span className="text-xl">{opt.emoji}</span>
                      <div className="min-w-0 flex-1">
                        <div className="text-sm font-medium text-text-primary">
                          {opt.title}
                        </div>
                        <div className="truncate text-[11px] text-text-faint">
                          {opt.disabled ? "Coming soon" : opt.subtitle}
                        </div>
                      </div>
                      {starting && isCurrent && (
                        <div className="h-4 w-4 animate-spin rounded-full border-2 border-accent/30 border-t-accent" />
                      )}
                    </button>
                  );
                })}

                <button
                  type="button"
                  onClick={handleCreateNew}
                  className="mt-1 flex w-full items-center justify-center gap-2 rounded-lg border border-dashed border-border-subtle px-4 py-2.5 text-xs text-text-muted transition-colors hover:bg-surface-2 hover:text-text-primary"
                >
                  <span aria-hidden="true">+</span>
                  <span>Create new mode</span>
                </button>
              </div>

              {/* Pre-call context: collapsed by default; whatever's here when
                  a mode is picked rides along into the session. */}
              <div className="mt-3 border-t border-border-subtle pt-3">
                {contextOpen ? (
                  <div className="flex flex-col gap-2">
                    <label className="text-[11px] uppercase tracking-wider text-text-faint">
                      Context for the coach
                    </label>
                    <textarea
                      value={notes}
                      onChange={(e) => setNotes(e.target.value)}
                      rows={3}
                      maxLength={4000}
                      placeholder="Who you're talking to, what you want to learn, anything the coach should watch for…"
                      className="w-full resize-none rounded-lg border border-border-subtle bg-surface-0 px-3 py-2 text-xs text-text-primary placeholder:text-text-faint focus:border-accent/60 focus:outline-none"
                    />
                    <input
                      type="text"
                      value={company}
                      onChange={(e) => setCompany(e.target.value)}
                      maxLength={200}
                      placeholder="Their company or email (acme.com, jane@gmail.com) — links past calls"
                      className="w-full rounded-lg border border-border-subtle bg-surface-0 px-3 py-2 text-xs text-text-primary placeholder:text-text-faint focus:border-accent/60 focus:outline-none"
                    />
                  </div>
                ) : (
                  <button
                    type="button"
                    onClick={() => setContextOpen(true)}
                    className="flex w-full items-center justify-center gap-2 rounded-lg px-4 py-2 text-xs text-text-muted transition-colors hover:bg-surface-2 hover:text-text-primary"
                  >
                    <span aria-hidden="true">✎</span>
                    <span>Add context for this call</span>
                  </button>
                )}
              </div>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
