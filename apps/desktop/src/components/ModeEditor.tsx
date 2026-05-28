import { useMemo, useState } from "react";
import Button from "@/components/Button";
import Card from "@/components/Card";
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
  };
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

  // Editor pane state — null until the user compiles for the first time
  // (or, for edits, seeded from the existing CustomMode).
  const [working, setWorking] = useState<EditableMode | null>(
    mode ? fromCustomMode(mode) : null,
  );

  const [compiling, setCompiling] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const hasWorking = working !== null;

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
      setWorking((prev) => mergeCompile(prev, result));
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
      const compiled = toCompiled(working);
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

  return (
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
          <Button size="sm" variant="ghost" onClick={onClose} disabled={saving}>
            Cancel
          </Button>
        </div>
      </div>

      <div className="space-y-6 px-6 py-5">
        <section>
          <label className="text-xs text-text-faint">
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
            maxLength={4000}
            disabled={compiling || saving}
            className="mt-2 w-full resize-y rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none disabled:opacity-60"
          />
          <div className="mt-1 text-right text-[10px] text-text-faint">
            {description.length}/4000
          </div>
        </section>

        <section>
          <UrlIngestionList
            urls={urls}
            onChange={setUrls}
            disabled={compiling || saving}
          />
        </section>

        <section className="flex items-center justify-between gap-3 border-t border-border-subtle pt-4">
          <span className="text-[11px] text-text-faint">
            Compilation takes ~10s and runs through your backend proxy.
            Re-compile preserves rules you've edited.
          </span>
          <Button
            size="sm"
            onClick={() => void handleCompile()}
            disabled={compiling || saving || !description.trim()}
          >
            {compileButtonLabel}
          </Button>
        </section>

        {hasWorking && working && (
          <>
            <section className="rounded-lg border border-border-subtle bg-surface-0 px-4 py-4">
              <div className="flex items-start gap-3">
                <div className="flex shrink-0 flex-col items-center gap-1">
                  <input
                    type="text"
                    value={working.emoji}
                    onChange={(e) =>
                      patchWorking({ emoji: e.target.value })
                    }
                    maxLength={4}
                    className="h-10 w-10 rounded-md border border-border-subtle bg-surface-1 text-center text-xl focus:border-accent focus:outline-none"
                    style={{ backgroundColor: `${working.accent_color}22` }}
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
          </>
        )}

        {error && (
          <div className="rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-xs text-red-300">
            {error}
          </div>
        )}

        <section className="flex items-center justify-end gap-2 border-t border-border-subtle pt-4">
          <Button
            size="sm"
            variant="ghost"
            onClick={onClose}
            disabled={saving}
          >
            Cancel
          </Button>
          <Button
            size="sm"
            onClick={() => void handleSave()}
            disabled={!hasWorking || saving || compiling}
          >
            {saving ? "Saving…" : isEdit ? "Save changes" : "Save mode"}
          </Button>
        </section>
      </div>
    </Card>
  );
}
