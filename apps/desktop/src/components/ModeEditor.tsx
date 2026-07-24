import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import Button from "@/components/Button";
import Card from "@/components/Card";
import EmojiPicker from "@/components/EmojiPicker";
import RuleCardEditor from "@/components/RuleCardEditor";
import UrlIngestionList from "@/components/UrlIngestionList";
import {
  compileCustomModePreview,
  saveCustomMode,
  updateCustomMode,
} from "@/lib/ipc";
import type {
  CompiledMode,
  CustomMode,
  IngestedUrl,
  MethodologyRule,
  ModeSource,
  SharedTrigger,
} from "@/lib/types";

interface ModeEditorProps {
  /** When null, the editor is in create mode. When set, it's editing
   *  that mode (a non-subscriber, owned row — the caller is responsible
   *  for blocking edits to subscriber rows). */
  mode: CustomMode | null;
  onClose: () => void;
  onSaved: (saved: CustomMode) => void;
}

const NUDGE_LEVEL_LABELS = [
  "Minimal — only flag clear, high-confidence issues",
  "Low — lean toward silence on borderline cases",
  "Balanced — flag clear issues, skip borderline cases",
  "Active — surface patterns early before they become habits",
  "Maximum — flag any plausible issue, coach often",
];

const DEFAULT_NUDGE_LEVEL = 3;

function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    window.matchMedia?.("(prefers-reduced-motion: reduce)").matches === true
  );
}

/** Bring an element to the top of the viewport. Falls back to an instant
 *  jump when the user has reduced-motion enabled. `scrollMarginTop` on the
 *  target keeps it clear of the sticky top nav. */
function scrollElementIntoView(el: HTMLElement | null): void {
  if (!el) return;
  el.scrollIntoView({
    behavior: prefersReducedMotion() ? "auto" : "smooth",
    block: "start",
  });
}

/** A rule with a local dirty flag so re-compile knows to preserve it.
 *  The flag never leaves the editor — it's stripped before save. */
interface EditableRule extends MethodologyRule {
  __dirty?: boolean;
}

interface EditableMode {
  label: string;
  emoji: string;
  accent_color: string;
  persona: string;
  one_liner: string;
  coach_rules: EditableRule[];
  guidance_focus: string[];
  shared_triggers: SharedTrigger[];
  nudge_level: number;
  // Seat labels are compiler-set and not edited here, but must survive the
  // editor round-trip so they persist (per-rule `target` rides along on the
  // rule spreads below).
  user_label?: string;
  counterpart_label?: string;
}

function fromCustomMode(m: CustomMode): EditableMode {
  return {
    label: m.label,
    emoji: m.emoji,
    accent_color: m.accent_color,
    persona: m.persona,
    one_liner: m.one_liner,
    coach_rules: m.coach_rules.map((r) => ({ ...r })),
    guidance_focus: [...m.guidance_focus],
    shared_triggers: [...m.shared_triggers],
    nudge_level: m.nudge_level ?? DEFAULT_NUDGE_LEVEL,
    user_label: m.user_label,
    counterpart_label: m.counterpart_label,
  };
}

function fromCompiled(c: CompiledMode): EditableMode {
  return {
    label: c.label,
    emoji: c.emoji,
    accent_color: c.accent_color,
    persona: c.persona,
    one_liner: c.one_liner,
    coach_rules: c.coach_rules.map((r) => ({ ...r })),
    guidance_focus: [...c.guidance_focus],
    shared_triggers: [...c.shared_triggers],
    nudge_level: c.nudge_level ?? DEFAULT_NUDGE_LEVEL,
    user_label: c.user_label,
    counterpart_label: c.counterpart_label,
  };
}

function toCompiled(e: EditableMode): CompiledMode {
  return {
    label: e.label,
    emoji: e.emoji,
    accent_color: e.accent_color,
    persona: e.persona,
    one_liner: e.one_liner,
    coach_rules: e.coach_rules.map((r) => {
      // strip the local dirty flag before persisting
      const { __dirty: _drop, ...rest } = r;
      void _drop;
      return rest;
    }),
    guidance_focus: e.guidance_focus,
    shared_triggers: e.shared_triggers,
    nudge_level: e.nudge_level,
    user_label: e.user_label,
    counterpart_label: e.counterpart_label,
  };
}

/** Merge a freshly-compiled CompiledMode into the editor working copy,
 *  preserving rules the user has touched (matched by id) and dropping
 *  rules the user explicitly deleted. New rules in the compile output
 *  get appended at the end. */
function mergeCompile(
  prev: EditableMode | null,
  next: CompiledMode,
): EditableMode {
  if (!prev) return fromCompiled(next);
  const prevById = new Map(prev.coach_rules.map((r) => [r.id, r]));
  const mergedRules: EditableRule[] = [];
  // Keep user-edited rules in their existing order; replace with the
  // fresh compile output for rules the user hasn't touched yet.
  for (const r of prev.coach_rules) {
    if (r.__dirty) {
      mergedRules.push(r);
    } else {
      const fresh = next.coach_rules.find((nr) => nr.id === r.id);
      if (fresh) {
        mergedRules.push({ ...fresh });
      } else {
        mergedRules.push(r);
      }
    }
  }
  // Append new rules from the compile output that weren't in the
  // previous working copy.
  for (const r of next.coach_rules) {
    if (!prevById.has(r.id)) {
      mergedRules.push({ ...r });
    }
  }
  return {
    label: prev.label,
    emoji: prev.emoji,
    accent_color: prev.accent_color,
    persona: prev.persona,
    one_liner: prev.one_liner,
    coach_rules: mergedRules,
    guidance_focus: next.guidance_focus,
    shared_triggers: next.shared_triggers,
    nudge_level: prev.nudge_level,
    // Seat labels follow the fresh compile, like guidance/triggers.
    user_label: next.user_label,
    counterpart_label: next.counterpart_label,
  };
}

function StepPill({
  index,
  label,
  active,
  done,
}: {
  index: number;
  label: string;
  active: boolean;
  done: boolean;
}): JSX.Element {
  const dotClass = active
    ? "border-accent bg-accent text-surface-0"
    : done
      ? "border-accent/50 bg-accent/15 text-accent"
      : "border-border-subtle bg-surface-0 text-text-faint";
  const labelClass = active
    ? "text-text-primary"
    : done
      ? "text-text-muted"
      : "text-text-faint";
  return (
    <li className="flex items-center gap-1.5">
      <span
        className={`flex h-5 w-5 shrink-0 items-center justify-center rounded-full border text-[10px] font-medium ${dotClass}`}
        aria-hidden="true"
      >
        {done ? "✓" : index}
      </span>
      <span className={`font-medium ${labelClass}`}>{label}</span>
    </li>
  );
}

function StepConnector({ done }: { done: boolean }): JSX.Element {
  return (
    <li
      aria-hidden="true"
      className={`h-px w-5 ${done ? "bg-accent/40" : "bg-border-subtle"}`}
    />
  );
}

export default function ModeEditor({
  mode,
  onClose,
  onSaved,
}: ModeEditorProps): JSX.Element {
  const isEdit = mode !== null;

  // Compose pane state — for new modes this is empty; for edits we seed
  // from the source the backend persisted at compile time.
  const [description, setDescription] = useState<string>(
    mode?.source.free_form_description ?? "",
  );
  const [urls, setUrls] = useState<IngestedUrl[]>(
    mode?.source.ingested_urls ?? [],
  );
  const [nudgeLevel, setNudgeLevel] = useState<number>(
    mode?.nudge_level ?? DEFAULT_NUDGE_LEVEL,
  );

  // Editor pane state — null until the user compiles for the first time
  // (or, for edits, seeded from the existing CustomMode).
  const [working, setWorking] = useState<EditableMode | null>(
    mode ? fromCustomMode(mode) : null,
  );

  const [compiling, setCompiling] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const hasWorking = working !== null;

  const rootRef = useRef<HTMLDivElement | null>(null);
  const editorPaneRef = useRef<HTMLDivElement | null>(null);
  // Set when a fresh compile has just produced an editor pane to reveal;
  // consumed by the layout effect below so we only scroll on the explicit
  // compile transition, never on every keystroke / re-render.
  const pendingRevealRef = useRef(false);

  useEffect(() => {
    setDescription(mode?.source.free_form_description ?? "");
    setUrls(mode?.source.ingested_urls ?? []);
    setNudgeLevel(mode?.nudge_level ?? DEFAULT_NUDGE_LEVEL);
    setWorking(mode ? fromCustomMode(mode) : null);
    setError(null);
    setCompiling(false);
    setSaving(false);
    pendingRevealRef.current = false;
  }, [mode]);

  // Reveal the editor as soon as it mounts (Create or Edit) so the user
  // sees that clicking the button did something, even when it renders far
  // down the page.
  useEffect(() => {
    const id = requestAnimationFrame(() => scrollElementIntoView(rootRef.current));
    return () => cancelAnimationFrame(id);
  }, []);

  // After a compile populates the editor pane, bring that pane into view.
  // useLayoutEffect so the scroll fires once the freshly-rendered rules are
  // in the DOM. Guarded by pendingRevealRef so a re-render (e.g. typing in
  // a rule card) never re-triggers it.
  useLayoutEffect(() => {
    if (!pendingRevealRef.current || !hasWorking) return;
    pendingRevealRef.current = false;
    const id = requestAnimationFrame(() =>
      scrollElementIntoView(editorPaneRef.current),
    );
    return () => cancelAnimationFrame(id);
  });

  async function handleCompile(): Promise<void> {
    const trimmed = description.trim();
    if (!trimmed) {
      setError("Describe the mode first.");
      return;
    }
    setError(null);
    setCompiling(true);
    try {
      const result = await compileCustomModePreview(trimmed, {
        urlSummaries: urls,
        persona: working?.persona,
      });
      pendingRevealRef.current = true;
      setWorking((prev) => {
        const merged = mergeCompile(prev, result);
        merged.nudge_level = nudgeLevel;
        return merged;
      });
    } catch (e) {
      setError(
        `Compile failed: ${e instanceof Error ? e.message : String(e)}`,
      );
    } finally {
      setCompiling(false);
    }
  }

  function patchWorking(patch: Partial<EditableMode>): void {
    setWorking((prev) => (prev ? { ...prev, ...patch } : prev));
  }

  function updateRule(idx: number, next: MethodologyRule): void {
    setWorking((prev) => {
      if (!prev) return prev;
      const rules = [...prev.coach_rules];
      rules[idx] = { ...next, __dirty: true };
      return { ...prev, coach_rules: rules };
    });
  }

  function deleteRule(idx: number): void {
    setWorking((prev) => {
      if (!prev) return prev;
      return {
        ...prev,
        coach_rules: prev.coach_rules.filter((_, i) => i !== idx),
      };
    });
  }

  function moveRule(idx: number, dir: -1 | 1): void {
    setWorking((prev) => {
      if (!prev) return prev;
      const next = [...prev.coach_rules];
      const target = idx + dir;
      if (target < 0 || target >= next.length) return prev;
      const tmp = next[idx]!;
      next[idx] = next[target]!;
      next[target] = tmp;
      return { ...prev, coach_rules: next };
    });
  }

  function addEmptyRule(): void {
    setWorking((prev) => {
      if (!prev) return prev;
      const newId = `custom-${prev.coach_rules.length + 1}`;
      const newRule: EditableRule = {
        id: newId,
        name: "New rule",
        family: "test-the-signal",
        trigger: "",
        examples: [],
        nudge_action: "",
        emoji_default: "🔎",
        __dirty: true,
      };
      return { ...prev, coach_rules: [...prev.coach_rules, newRule] };
    });
  }

  async function handleSave(): Promise<void> {
    if (!working) return;
    setError(null);
    setSaving(true);
    try {
      const compiled = toCompiled({ ...working, nudge_level: nudgeLevel });
      let saved: CustomMode;
      if (mode) {
        // Build a full CustomMode payload. Source.compiled_at + version
        // are carried over from the existing row; the backend bumps
        // version server-side.
        const updatedSource: ModeSource = {
          free_form_description: description.trim(),
          ingested_urls: urls,
          compiled_at: mode.source.compiled_at,
          compiler_model: mode.source.compiler_model,
        };
        const payload: CustomMode = {
          ...mode,
          ...compiled,
          source: updatedSource,
        };
        saved = await updateCustomMode(mode.id, payload);
      } else {
        saved = await saveCustomMode(compiled, description.trim());
      }
      onSaved(saved);
    } catch (e) {
      setError(
        `Save failed: ${e instanceof Error ? e.message : String(e)}`,
      );
    } finally {
      setSaving(false);
    }
  }

  const ruleCount = working?.coach_rules.length ?? 0;
  const compileButtonLabel = useMemo(() => {
    if (compiling) return "Compiling…";
    return hasWorking ? "Re-compile" : "Compile";
  }, [compiling, hasWorking]);

  // The describe step is "active" until the user has a compiled rulebook;
  // after that the review/edit step takes over as the focus. Edits open
  // straight on the review step.
  const onReviewStep = hasWorking;

  return (
    <div ref={rootRef} className="scroll-mt-20">
      <Card className="overflow-hidden">
      <div className="border-b border-border-subtle px-6 py-4">
        <div className="flex items-start justify-between gap-4">
          <div>
            <h2 className="text-sm font-medium text-text-primary">
              {isEdit ? "Edit mode" : "New mode"}
            </h2>
            <p className="mt-1 text-xs text-text-faint">
              {isEdit
                ? "Edit the rulebook directly, or re-compile from a revised description. Saving bumps the version and pushes updates to anyone subscribed to your share link."
                : "Describe the kind of call you take. Nugget compiles a starter rulebook you can edit before saving."}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            {hasWorking && (
              <Button
                size="sm"
                variant="primary"
                onClick={() => void handleSave()}
                disabled={saving || compiling}
              >
                {saving ? "Saving…" : isEdit ? "Save changes" : "Save mode"}
              </Button>
            )}
            <Button size="sm" variant="ghost" onClick={onClose} disabled={saving}>
              Cancel
            </Button>
          </div>
        </div>

        <ol className="mt-4 flex items-center gap-2 text-[11px]">
          <StepPill index={1} label="Describe" active={!onReviewStep} done={onReviewStep} />
          <StepConnector done={onReviewStep} />
          <StepPill
            index={2}
            label="Review & edit rules"
            active={onReviewStep}
            done={false}
          />
          <StepConnector done={false} />
          <StepPill index={3} label="Save" active={false} done={false} />
        </ol>
      </div>

      <div className="space-y-6 px-6 py-5">
        <section
          className={
            onReviewStep
              ? "rounded-lg border border-border-subtle bg-surface-0/40 px-4 py-4"
              : undefined
          }
        >
          <h3 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Step 1 — Describe
          </h3>
          <label className="mt-3 block text-xs text-text-faint">
            Describe the mode
          </label>
          <textarea
            value={description}
            onChange={(e) => {
              setDescription(e.target.value);
              if (error) setError(null);
            }}
            placeholder={`e.g. I'm a seed VC taking founder pitches. I want to catch when I'm getting wooed by hype instead of probing the business — fuzzy TAM math, traction claims without comparables, founder-market-fit handwaving, no clear ask.`}
            rows={6}
            maxLength={100000}
            disabled={compiling || saving}
            className="mt-2 w-full resize-y rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none disabled:opacity-60"
          />
          <div className="mt-1 text-right text-[10px] text-text-faint">
            {description.length.toLocaleString()}/100,000
          </div>

          <div className="mt-5">
            <UrlIngestionList
              urls={urls}
              onChange={setUrls}
              disabled={compiling || saving}
            />
          </div>

          <div className="mt-5">
            <label className="text-xs text-text-faint">
              Coaching intensity
            </label>
            <div className="mt-2 flex items-center gap-3">
              <span className="shrink-0 text-[11px] text-text-faint">
                Fewer nudges
              </span>
              <input
                type="range"
                min={1}
                max={5}
                step={1}
                value={nudgeLevel}
                onChange={(e) => setNudgeLevel(Number(e.target.value))}
                disabled={compiling || saving}
                className="h-1.5 flex-1 cursor-pointer appearance-none rounded-full bg-surface-2 accent-accent disabled:opacity-60"
              />
              <span className="shrink-0 text-[11px] text-text-faint">
                More nudges
              </span>
            </div>
            <p className="mt-1 text-center text-[10px] text-text-faint">
              {NUDGE_LEVEL_LABELS[nudgeLevel - 1]}
            </p>
          </div>

          <div className="mt-4 flex items-center justify-between gap-3 border-t border-border-subtle pt-4">
            <span className="text-[11px] text-text-faint">
              Compilation takes ~10s and runs through your backend proxy.
              {onReviewStep && " Re-compile preserves rules you've edited."}
            </span>
            <Button
              size={onReviewStep ? "sm" : "md"}
              variant={onReviewStep ? "outline" : "primary"}
              onClick={() => void handleCompile()}
              disabled={compiling || saving || !description.trim()}
            >
              {compileButtonLabel}
            </Button>
          </div>
        </section>

        {hasWorking && working && (
          <div ref={editorPaneRef} className="scroll-mt-20 space-y-6">
            <h3 className="text-xs uppercase tracking-[0.16em] text-text-faint">
              Step 2 — Review &amp; edit rules
            </h3>
            <p className="-mt-3 text-[11px] text-text-faint">
              Nugget drafted the rulebook below from your description. Tweak
              anything, reorder or remove rules, then save.
            </p>
            <section className="rounded-lg border border-border-subtle bg-surface-0 px-4 py-4">
              <div className="flex items-start gap-3">
                <div className="flex shrink-0 flex-col items-center gap-1">
                  <EmojiPicker
                    value={working.emoji}
                    onChange={(emoji) => patchWorking({ emoji })}
                    tintColor={working.accent_color}
                  />
                  <input
                    type="text"
                    value={working.accent_color}
                    onChange={(e) =>
                      patchWorking({ accent_color: e.target.value })
                    }
                    placeholder="#7c3aed"
                    maxLength={9}
                    className="w-16 rounded border border-border-subtle bg-surface-1 px-1 py-0.5 text-center font-mono text-[10px] text-text-faint focus:border-accent focus:outline-none"
                  />
                </div>
                <div className="grid flex-1 gap-2">
                  <div>
                    <label className="text-[10px] uppercase tracking-wider text-text-faint">
                      Label
                    </label>
                    <input
                      type="text"
                      value={working.label}
                      onChange={(e) =>
                        patchWorking({ label: e.target.value })
                      }
                      maxLength={60}
                      className="mt-0.5 w-full rounded-md border border-border-subtle bg-surface-1 px-2 py-1.5 text-sm font-medium text-text-primary focus:border-accent focus:outline-none"
                    />
                  </div>
                  <div>
                    <label className="text-[10px] uppercase tracking-wider text-text-faint">
                      Persona
                    </label>
                    <input
                      type="text"
                      value={working.persona}
                      onChange={(e) =>
                        patchWorking({ persona: e.target.value })
                      }
                      maxLength={120}
                      className="mt-0.5 w-full rounded-md border border-border-subtle bg-surface-1 px-2 py-1.5 text-sm text-text-primary focus:border-accent focus:outline-none"
                    />
                  </div>
                  <div>
                    <label className="text-[10px] uppercase tracking-wider text-text-faint">
                      One-liner
                    </label>
                    <input
                      type="text"
                      value={working.one_liner}
                      onChange={(e) =>
                        patchWorking({ one_liner: e.target.value })
                      }
                      maxLength={140}
                      className="mt-0.5 w-full rounded-md border border-border-subtle bg-surface-1 px-2 py-1.5 text-sm text-text-primary focus:border-accent focus:outline-none"
                    />
                  </div>
                </div>
              </div>

              {working.shared_triggers.length > 0 && (
                <div className="mt-3 flex flex-wrap items-center gap-1.5">
                  <span className="text-[10px] uppercase tracking-wider text-text-faint">
                    Shared triggers:
                  </span>
                  {working.shared_triggers.map((t) => (
                    <span
                      key={t}
                      className="rounded-full border border-border-subtle px-2 py-0.5 text-[10px] text-text-faint"
                    >
                      {t}
                    </span>
                  ))}
                </div>
              )}

              {working.guidance_focus.length > 0 && (
                <div className="mt-2 flex flex-wrap items-center gap-1.5">
                  <span className="text-[10px] uppercase tracking-wider text-text-faint">
                    Guidance focus:
                  </span>
                  {working.guidance_focus.map((f) => (
                    <span
                      key={f}
                      className="rounded-full border border-border-subtle px-2 py-0.5 text-[10px] text-text-faint"
                    >
                      {f}
                    </span>
                  ))}
                </div>
              )}
            </section>

            <section>
              <div className="flex items-center justify-between">
                <h3 className="text-xs uppercase tracking-[0.16em] text-text-faint">
                  Rules ({ruleCount})
                </h3>
                <button
                  type="button"
                  onClick={addEmptyRule}
                  className="rounded px-2 py-1 text-[11px] text-text-faint hover:bg-surface-2 hover:text-text-primary"
                >
                  + Add rule
                </button>
              </div>
              {ruleCount === 0 ? (
                <p className="mt-2 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs text-amber-300">
                  This mode has no rules — sessions will run with only the
                  safety floor.
                </p>
              ) : (
                <div className="mt-2 space-y-3">
                  {working.coach_rules.map((rule, idx) => (
                    <RuleCardEditor
                      key={rule.id}
                      rule={rule}
                      index={idx}
                      total={ruleCount}
                      onChange={(next) => updateRule(idx, next)}
                      onDelete={() => deleteRule(idx)}
                      onMoveUp={() => moveRule(idx, -1)}
                      onMoveDown={() => moveRule(idx, 1)}
                    />
                  ))}
                </div>
              )}
            </section>
          </div>
        )}

        {error && (
          <div className="rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-xs text-red-300">
            {error}
          </div>
        )}

        <section className="flex items-center justify-end gap-2 border-t border-border-subtle pt-4">
          <span className="mr-auto text-[11px] text-text-faint">
            {onReviewStep
              ? "Step 3 — Save adds this mode to the picker on your home screen."
              : "Compile a rulebook above to continue."}
          </span>
          <Button
            size="md"
            variant="ghost"
            onClick={onClose}
            disabled={saving}
          >
            Cancel
          </Button>
          <Button
            size="md"
            variant="primary"
            onClick={() => void handleSave()}
            disabled={!hasWorking || saving || compiling}
          >
            {saving ? "Saving…" : isEdit ? "Save changes" : "Save mode"}
          </Button>
        </section>
      </div>
      </Card>
    </div>
  );
}
