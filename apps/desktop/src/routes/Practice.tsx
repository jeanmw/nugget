import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import { motion } from "framer-motion";
import { Headphones, Pencil, Plus, RotateCcw, Trash2 } from "lucide-react";
import Button from "@/components/Button";
import {
  compilePracticePersona,
  deletePracticePersona,
  getPracticeDefaultArm,
  getSettings,
  listCustomModes,
  listDeletedPracticePersonas,
  listPracticeArchetypes,
  listPracticePersonas,
  recordPracticeCreateModeClicked,
  restorePracticePersona,
  savePracticePersona,
  startPracticeSession,
  updatePracticePersona,
  updateSettings,
} from "@/lib/ipc";
import type {
  CompiledPersona,
  CustomMode,
  PracticePersona,
  SessionMode,
} from "@/lib/types";
import {
  DISCOVERY_MODE,
  FUNDRAISING_MODE,
  GENERAL_MODE,
  SALES_MODE,
  sessionModeEquals,
  sessionModeToWire,
} from "@/lib/types";

interface ModeChip {
  mode: SessionMode;
  emoji: string;
  title: string;
}

const BUILTIN_CHIPS: ModeChip[] = [
  { mode: DISCOVERY_MODE, emoji: "🔍", title: "Discovery" },
  { mode: SALES_MODE, emoji: "💼", title: "Sales" },
  { mode: FUNDRAISING_MODE, emoji: "💰", title: "Fundraising" },
];

// Aura-2 voices — must stay in sync with ALLOWED_VOICES in
// apps/desktop/src-tauri/src/practice/persona.rs (unknown voices fall
// back server-side, so drift is non-fatal).
const VOICES: { id: string; label: string }[] = [
  { id: "aura-2-thalia-en", label: "Thalia — clear (US female)" },
  { id: "aura-2-asteria-en", label: "Asteria — warm (US female)" },
  { id: "aura-2-luna-en", label: "Luna — friendly (US female)" },
  { id: "aura-2-athena-en", label: "Athena — calm (UK female)" },
  { id: "aura-2-orion-en", label: "Orion — approachable (US male)" },
  { id: "aura-2-arcas-en", label: "Arcas — natural (US male)" },
  { id: "aura-2-zeus-en", label: "Zeus — authoritative (US male)" },
  { id: "aura-2-draco-en", label: "Draco — warm (UK male)" },
];

function isArchetype(id: string): boolean {
  return id.startsWith("builtin:");
}

interface EditorState {
  editingId: string | null;
  // When set, saving creates a NEW persona and hides this archetype —
  // "editing" a built-in forks it into an editable copy.
  forkFrom: string | null;
  description: string;
  draft: CompiledPersona | null;
  callType: string;
}

/**
 * Practice Mode setup (Pass 2): pick the coach mode (any builtin or
 * custom), the counterpart persona (call-type-owned archetype cards,
 * your saved personas, or describe-your-own → mode-aware compiler), and
 * the coached/uncoached arm — two explicit cards whose pre-selection is
 * counterbalanced per install. Personas can be edited, deleted, and
 * restored; built-in archetypes fork-on-edit and hide-on-delete.
 */
export default function Practice(): JSX.Element {
  const navigate = useNavigate();
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [mode, setMode] = useState<SessionMode>(FUNDRAISING_MODE);
  const [customModes, setCustomModes] = useState<CustomMode[]>([]);
  const [archetypes, setArchetypes] = useState<PracticePersona[]>([]);
  const [personas, setPersonas] = useState<PracticePersona[]>([]);
  const [hiddenArchetypes, setHiddenArchetypes] = useState<string[]>([]);
  const [deleted, setDeleted] = useState<PracticePersona[]>([]);
  const [personaId, setPersonaId] = useState<string>(
    "builtin:skeptical-seed-vc",
  );
  const [coached, setCoached] = useState<boolean>(true);
  const [scenario, setScenario] = useState<string>("");

  // Persona editor (create / edit / fork). Closed when null.
  const [editor, setEditor] = useState<EditorState | null>(null);
  const [compiling, setCompiling] = useState(false);
  const [saving, setSaving] = useState(false);
  const [editorError, setEditorError] = useState<string | null>(null);

  useEffect(() => {
    listPracticeArchetypes().then(setArchetypes).catch(() => setArchetypes([]));
    listPracticePersonas().then(setPersonas).catch(() => setPersonas([]));
    listCustomModes().then(setCustomModes).catch(() => setCustomModes([]));
    listDeletedPracticePersonas().then(setDeleted).catch(() => setDeleted([]));
    getSettings()
      .then((s) => {
        const hp = (s as { practice?: { hidden_archetypes?: string[] } }).practice
          ?.hidden_archetypes;
        setHiddenArchetypes(Array.isArray(hp) ? hp : []);
      })
      .catch(() => setHiddenArchetypes([]));
    getPracticeDefaultArm()
      .then((arm) => setCoached(arm === "coached"))
      .catch(() => setCoached(true));
  }, []);

  const modeWire = sessionModeToWire(mode);

  // General and custom coach modes have no native archetype set, so they
  // act as wildcards (any persona is offerable); the three curated
  // builtins filter STRICTLY to personas that own that call type. An
  // untagged persona (no modes) shows only under the wildcards.
  const isWildcardMode =
    mode.kind === "custom" || sessionModeEquals(mode, GENERAL_MODE);
  const allPersonas = useMemo(
    () => [
      ...archetypes.filter((a) => !hiddenArchetypes.includes(a.id)),
      ...personas,
    ],
    [archetypes, personas, hiddenArchetypes],
  );
  const matchesMode = (p: PracticePersona): boolean =>
    isWildcardMode || p.modes.includes(modeWire);

  const visiblePersonas = useMemo(
    () => allPersonas.filter(matchesMode),
    [allPersonas, modeWire, isWildcardMode],
  );
  // Personas tagged to OTHER call types (or uncategorized) — offered for
  // reuse so one can be pulled deliberately into this call type.
  const reusablePersonas = useMemo(
    () => allPersonas.filter((p) => !matchesMode(p)),
    [allPersonas, modeWire, isWildcardMode],
  );

  const hiddenArchetypeObjects = useMemo(
    () => archetypes.filter((a) => hiddenArchetypes.includes(a.id)),
    [archetypes, hiddenArchetypes],
  );

  // Keep the selection valid as the call type changes: if the selected
  // persona isn't offered under the new mode, snap to the first that is.
  useEffect(() => {
    if (visiblePersonas.length === 0) {
      if (personaId !== "") setPersonaId("");
      return;
    }
    if (!visiblePersonas.some((p) => p.id === personaId)) {
      setPersonaId(visiblePersonas[0]!.id);
    }
  }, [visiblePersonas, personaId]);

  const callTypeOptions = useMemo(
    () => [
      { value: "discovery", label: "Discovery" },
      { value: "sales", label: "Sales" },
      { value: "fundraising", label: "Fundraising" },
      ...customModes.map((cm) => ({ value: `custom:${cm.id}`, label: cm.label })),
    ],
    [customModes],
  );

  function openCreate(): void {
    setEditorError(null);
    setEditor({
      editingId: null,
      forkFrom: null,
      description: "",
      draft: null,
      callType: isWildcardMode ? "discovery" : modeWire,
    });
  }

  function openEdit(p: PracticePersona): void {
    setEditorError(null);
    // Archetypes are compiled-in and read-only, so editing one forks it
    // into an editable copy and hides the original.
    const forking = isArchetype(p.id);
    setEditor({
      editingId: forking ? null : p.id,
      forkFrom: forking ? p.id : null,
      description: p.source?.free_form_description ?? "",
      draft: { label: p.label, role: p.role, voice: p.voice, prompt: p.prompt },
      callType: p.modes[0] ?? (isWildcardMode ? "discovery" : modeWire),
    });
  }

  // For a custom call type, hand the compiler a brief describing that
  // counterpart so it shapes behavior the way the built-in methodologies
  // do — derived from the custom coach mode's own definition.
  function customModeBrief(callType: string): string | undefined {
    if (!callType.startsWith("custom:")) return undefined;
    const cm = customModes.find((m) => `custom:${m.id}` === callType);
    if (!cm) return undefined;
    const user = cm.user_label ?? "FOUNDER";
    const counterpart = cm.counterpart_label ?? "COUNTERPART";
    return `This is a "${cm.label}" conversation: ${cm.one_liner}. The user plays the ${user} and you are the ${counterpart}. Play the ${counterpart}'s side naturally — make the user earn substance, don't coach them.`;
  }

  async function handleCompile(): Promise<void> {
    if (!editor) return;
    const trimmed = editor.description.trim();
    if (!trimmed || compiling) return;
    setCompiling(true);
    setEditorError(null);
    try {
      const draft = await compilePracticePersona(
        trimmed,
        editor.callType,
        customModeBrief(editor.callType),
      );
      setEditor((e) => (e ? { ...e, draft } : e));
    } catch (e) {
      setEditorError(String(e));
    } finally {
      setCompiling(false);
    }
  }

  async function handleSaveEditor(): Promise<void> {
    if (!editor || !editor.draft || saving) return;
    setSaving(true);
    setEditorError(null);
    try {
      if (editor.editingId) {
        const original = personas.find((p) => p.id === editor.editingId);
        if (!original) throw new Error("persona not found");
        const updated: PracticePersona = {
          ...original,
          label: editor.draft.label,
          role: editor.draft.role,
          voice: editor.draft.voice,
          prompt: editor.draft.prompt,
          modes: editor.callType ? [editor.callType] : original.modes,
        };
        const saved = await updatePracticePersona(editor.editingId, updated);
        setPersonas((prev) => prev.map((p) => (p.id === saved.id ? saved : p)));
        setPersonaId(saved.id);
      } else {
        const saved = await savePracticePersona(
          editor.draft,
          editor.description.trim(),
          editor.callType,
        );
        setPersonas((prev) => [...prev, saved]);
        setPersonaId(saved.id);
        // Editing a built-in forks it: hide the original so there aren't
        // two near-identical cards.
        if (editor.forkFrom) await hideArchetype(editor.forkFrom);
      }
      setEditor(null);
    } catch (e) {
      setEditorError(String(e));
    } finally {
      setSaving(false);
    }
  }

  async function hideArchetype(id: string): Promise<void> {
    const next = Array.from(new Set([...hiddenArchetypes, id]));
    setHiddenArchetypes(next);
    if (personaId === id) setPersonaId("");
    try {
      await updateSettings({ practice: { hidden_archetypes: next } });
    } catch (e) {
      setError(String(e));
    }
  }

  async function unhideArchetype(id: string): Promise<void> {
    const next = hiddenArchetypes.filter((x) => x !== id);
    setHiddenArchetypes(next);
    try {
      await updateSettings({ practice: { hidden_archetypes: next } });
    } catch (e) {
      setError(String(e));
    }
  }

  // Delete is one-click and reversible from "Recently deleted" — no
  // confirm, so a mis-click is a painless undo rather than a dead end.
  async function handleDelete(p: PracticePersona): Promise<void> {
    if (isArchetype(p.id)) {
      await hideArchetype(p.id);
      return;
    }
    try {
      await deletePracticePersona(p.id);
      setPersonas((prev) => prev.filter((x) => x.id !== p.id));
      setDeleted((prev) => [p, ...prev.filter((x) => x.id !== p.id)]);
      if (personaId === p.id) setPersonaId("");
      if (editor?.editingId === p.id) setEditor(null);
    } catch (e) {
      setError(String(e));
    }
  }

  async function restoreAuthored(p: PracticePersona): Promise<void> {
    try {
      const saved = await restorePracticePersona(p.id);
      setPersonas((prev) => [...prev.filter((x) => x.id !== saved.id), saved]);
      setDeleted((prev) => prev.filter((x) => x.id !== p.id));
      setPersonaId(saved.id);
    } catch (e) {
      setError(String(e));
    }
  }

  async function handleReuse(p: PracticePersona): Promise<void> {
    try {
      const saved = await savePracticePersona(
        { label: p.label, role: p.role, voice: p.voice, prompt: p.prompt },
        p.source?.free_form_description ?? "",
        modeWire,
      );
      setPersonas((prev) => [...prev, saved]);
      setPersonaId(saved.id);
    } catch (e) {
      setError(String(e));
    }
  }

  async function handleStart(): Promise<void> {
    if (starting || !personaId) return;
    setStarting(true);
    setError(null);
    try {
      const sid = await startPracticeSession({ mode, personaId, coached, scenario });
      navigate(
        `/session/live?sid=${encodeURIComponent(sid)}&practice=1${coached ? "" : "&coached=0"}`,
      );
    } catch (e) {
      setStarting(false);
      setError(String(e));
      console.error("Failed to start practice session:", e);
    }
  }

  const draft = editor?.draft ?? null;
  const restorable = deleted.length + hiddenArchetypeObjects.length;

  return (
    <div className="flex flex-col items-center bg-surface-0 px-8 pt-12 pb-12">
      <motion.div
        initial={{ opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.4, ease: [0.2, 0.8, 0.2, 1] }}
        className="flex w-full max-w-2xl flex-col"
      >
        <h1 className="text-center font-serif text-4xl leading-tight text-text-primary">
          Practice a call.
        </h1>
        <p className="mx-auto mt-3 max-w-md text-center text-sm leading-relaxed text-text-muted">
          A spoken roleplay against an AI counterpart. Talk like it&apos;s a
          real call — it listens, pushes back, and stays quiet while you
          think. Interrupt it any time by talking over it.
        </p>

        {/* ── Coach mode ─────────────────────────────────────────── */}
        <h2 className="mt-10 text-xs font-medium uppercase tracking-wide text-text-faint">
          What kind of call
        </h2>
        <div className="mt-2 flex flex-wrap gap-2">
          {BUILTIN_CHIPS.map((chip) => {
            const selected = sessionModeEquals(mode, chip.mode);
            return (
              <button
                key={sessionModeToWire(chip.mode)}
                type="button"
                onClick={() => setMode(chip.mode)}
                className={`flex items-center gap-2 rounded-lg border px-3.5 py-2 text-sm transition-colors focus:outline-none focus:ring-2 focus:ring-accent/50 ${
                  selected
                    ? "border-accent/60 bg-accent/10 text-text-primary"
                    : "border-border-subtle bg-surface-1 text-text-muted hover:bg-surface-2"
                }`}
              >
                <span>{chip.emoji}</span>
                <span>{chip.title}</span>
              </button>
            );
          })}
          {customModes.map((cm) => {
            const cmMode: SessionMode = { kind: "custom", id: cm.id };
            const selected = sessionModeEquals(mode, cmMode);
            return (
              <button
                key={cm.id}
                type="button"
                onClick={() => setMode(cmMode)}
                style={selected ? { borderColor: cm.accent_color } : undefined}
                className={`flex items-center gap-2 rounded-lg border px-3.5 py-2 text-sm transition-colors focus:outline-none focus:ring-2 focus:ring-accent/50 ${
                  selected
                    ? "bg-accent/10 text-text-primary"
                    : "border-border-subtle bg-surface-1 text-text-muted hover:bg-surface-2"
                }`}
              >
                <span>{cm.emoji}</span>
                <span>{cm.label}</span>
              </button>
            );
          })}
          <button
            type="button"
            onClick={() => {
              void recordPracticeCreateModeClicked();
              navigate("/modes?new=1");
            }}
            className="flex items-center gap-2 rounded-lg border border-dashed border-border-subtle bg-transparent px-3.5 py-2 text-sm text-text-muted transition-colors hover:bg-surface-2 hover:text-text-primary focus:outline-none focus:ring-2 focus:ring-accent/50"
          >
            <span aria-hidden="true">+</span>
            <span>Build your own</span>
          </button>
        </div>

        {/* ── Counterpart persona ────────────────────────────────── */}
        <h2 className="mt-8 text-xs font-medium uppercase tracking-wide text-text-faint">
          Who you&apos;re talking to
        </h2>
        <div className="mt-2 grid grid-cols-1 gap-2 sm:grid-cols-2">
          {visiblePersonas.map((p) => {
            const selected = personaId === p.id;
            return (
              <div key={p.id} className="relative">
                <button
                  type="button"
                  onClick={() => setPersonaId(p.id)}
                  className={`w-full rounded-lg border px-4 py-3 pr-16 text-left transition-colors focus:outline-none focus:ring-2 focus:ring-accent/50 ${
                    selected
                      ? "border-accent/60 bg-accent/10"
                      : "border-border-subtle bg-surface-1 hover:bg-surface-2"
                  }`}
                >
                  <div className="text-sm font-medium text-text-primary">
                    {p.label}
                  </div>
                  <p className="mt-1 text-xs leading-relaxed text-text-muted">
                    {p.role}
                  </p>
                </button>
                <div className="absolute right-2 top-2 flex gap-1">
                  <button
                    type="button"
                    aria-label={`Edit ${p.label}`}
                    title={isArchetype(p.id) ? "Edit (makes your own copy)" : "Edit"}
                    onClick={() => openEdit(p)}
                    className="rounded p-1 text-text-faint transition-colors hover:bg-surface-2 hover:text-text-primary"
                  >
                    <Pencil size={13} />
                  </button>
                  <button
                    type="button"
                    aria-label={`Delete ${p.label}`}
                    title="Delete (restorable)"
                    onClick={() => handleDelete(p)}
                    className="rounded p-1 text-text-faint transition-colors hover:bg-signal-warn/10 hover:text-signal-warn"
                  >
                    <Trash2 size={13} />
                  </button>
                </div>
              </div>
            );
          })}

          {!editor && (
            <button
              type="button"
              onClick={openCreate}
              className="flex items-center justify-center gap-2 rounded-lg border border-dashed border-border-subtle px-4 py-3 text-xs text-text-muted transition-colors hover:bg-surface-2 hover:text-text-primary"
            >
              <Plus size={14} />
              <span>Create your own</span>
            </button>
          )}
        </div>

        {visiblePersonas.length === 0 && !editor && (
          <p className="mt-2 text-xs leading-relaxed text-text-muted">
            No personas for this call type yet — create one, or reuse one from
            another call type below.
          </p>
        )}

        {reusablePersonas.length > 0 && (
          <details className="mt-3 rounded-lg border border-border-subtle bg-surface-1 px-4 py-3">
            <summary className="cursor-pointer text-xs text-text-muted">
              Reuse a persona from another call type
            </summary>
            <div className="mt-2 flex flex-col gap-1.5">
              {reusablePersonas.map((p) => (
                <div
                  key={p.id}
                  className="flex items-center justify-between gap-3 rounded-md px-2 py-1.5 hover:bg-surface-2"
                >
                  <div className="min-w-0">
                    <div className="truncate text-xs font-medium text-text-primary">
                      {p.label}
                    </div>
                    <div className="truncate text-[11px] text-text-faint">
                      {p.role}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => handleReuse(p)}
                    className="shrink-0 rounded-md border border-border-subtle px-2.5 py-1 text-[11px] text-text-muted transition-colors hover:bg-surface-1 hover:text-text-primary"
                  >
                    Add
                  </button>
                </div>
              ))}
            </div>
          </details>
        )}

        {restorable > 0 && (
          <details className="mt-2 rounded-lg border border-border-subtle bg-surface-1 px-4 py-3">
            <summary className="cursor-pointer text-xs text-text-muted">
              Recently deleted ({restorable})
            </summary>
            <div className="mt-2 flex flex-col gap-1.5">
              {deleted.map((p) => (
                <div
                  key={p.id}
                  className="flex items-center justify-between gap-3 rounded-md px-2 py-1.5 hover:bg-surface-2"
                >
                  <div className="min-w-0">
                    <div className="truncate text-xs font-medium text-text-primary">
                      {p.label}
                    </div>
                    <div className="truncate text-[11px] text-text-faint">
                      {p.role}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => restoreAuthored(p)}
                    className="flex shrink-0 items-center gap-1 rounded-md border border-border-subtle px-2.5 py-1 text-[11px] text-text-muted transition-colors hover:bg-surface-1 hover:text-text-primary"
                  >
                    <RotateCcw size={11} />
                    Restore
                  </button>
                </div>
              ))}
              {hiddenArchetypeObjects.map((p) => (
                <div
                  key={p.id}
                  className="flex items-center justify-between gap-3 rounded-md px-2 py-1.5 hover:bg-surface-2"
                >
                  <div className="min-w-0">
                    <div className="truncate text-xs font-medium text-text-primary">
                      {p.label}{" "}
                      <span className="text-text-faint">(built-in)</span>
                    </div>
                    <div className="truncate text-[11px] text-text-faint">
                      {p.role}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => unhideArchetype(p.id)}
                    className="flex shrink-0 items-center gap-1 rounded-md border border-border-subtle px-2.5 py-1 text-[11px] text-text-muted transition-colors hover:bg-surface-1 hover:text-text-primary"
                  >
                    <RotateCcw size={11} />
                    Restore
                  </button>
                </div>
              ))}
            </div>
          </details>
        )}

        {editor && (
          <div className="mt-3 rounded-lg border border-border-subtle bg-surface-1 p-4">
            <div className="mb-2 text-xs font-medium text-text-primary">
              {editor.editingId
                ? "Edit persona"
                : editor.forkFrom
                  ? "Edit built-in (saves your own copy)"
                  : "Create a persona"}
            </div>
            <label className="text-xs text-text-muted">
              Describe the person you want to rehearse with
            </label>
            <textarea
              value={editor.description}
              onChange={(e) =>
                setEditor((s) => (s ? { ...s, description: e.target.value } : s))
              }
              rows={3}
              placeholder="e.g. A skeptical CFO at a mid-market manufacturer who has killed a dozen software purchases this year and never reveals budget on a first call…"
              className="mt-1 w-full resize-none rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:outline-none focus:ring-2 focus:ring-accent/50"
            />
            <div className="mt-2 flex items-center gap-2">
              <Button
                size="sm"
                variant={draft ? "ghost" : "primary"}
                disabled={compiling || !editor.description.trim()}
                onClick={handleCompile}
              >
                {compiling ? "Compiling…" : draft ? "Re-compile" : "Compile"}
              </Button>
              <Button size="sm" variant="ghost" onClick={() => setEditor(null)}>
                Cancel
              </Button>
            </div>
            {editorError && (
              <p className="mt-2 text-xs text-signal-warn">{editorError}</p>
            )}

            {draft && (
              <div className="mt-3 space-y-2 rounded-md border border-border-subtle bg-surface-0 p-3">
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  <label className="flex flex-col gap-1 text-[11px] text-text-faint">
                    Name
                    <input
                      value={draft.label}
                      onChange={(e) =>
                        setEditor((s) =>
                          s && s.draft
                            ? { ...s, draft: { ...s.draft, label: e.target.value } }
                            : s,
                        )
                      }
                      className="rounded-md border border-border-subtle bg-surface-1 px-2 py-1 text-sm text-text-primary focus:outline-none focus:ring-2 focus:ring-accent/50"
                    />
                  </label>
                  <label className="flex flex-col gap-1 text-[11px] text-text-faint">
                    Role
                    <input
                      value={draft.role}
                      onChange={(e) =>
                        setEditor((s) =>
                          s && s.draft
                            ? { ...s, draft: { ...s.draft, role: e.target.value } }
                            : s,
                        )
                      }
                      className="rounded-md border border-border-subtle bg-surface-1 px-2 py-1 text-sm text-text-primary focus:outline-none focus:ring-2 focus:ring-accent/50"
                    />
                  </label>
                  <label className="flex flex-col gap-1 text-[11px] text-text-faint">
                    Voice
                    <select
                      value={draft.voice}
                      onChange={(e) =>
                        setEditor((s) =>
                          s && s.draft
                            ? { ...s, draft: { ...s.draft, voice: e.target.value } }
                            : s,
                        )
                      }
                      className="rounded-md border border-border-subtle bg-surface-1 px-2 py-1 text-sm text-text-primary focus:outline-none focus:ring-2 focus:ring-accent/50"
                    >
                      {VOICES.map((v) => (
                        <option key={v.id} value={v.id}>
                          {v.label}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="flex flex-col gap-1 text-[11px] text-text-faint">
                    Call type
                    <select
                      value={editor.callType}
                      onChange={(e) =>
                        setEditor((s) => (s ? { ...s, callType: e.target.value } : s))
                      }
                      className="rounded-md border border-border-subtle bg-surface-1 px-2 py-1 text-sm text-text-primary focus:outline-none focus:ring-2 focus:ring-accent/50"
                    >
                      {callTypeOptions.map((o) => (
                        <option key={o.value} value={o.value}>
                          {o.label}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
                <label className="flex flex-col gap-1 text-[11px] text-text-faint">
                  Persona (spoken to the AI — edit freely)
                  <textarea
                    value={draft.prompt}
                    onChange={(e) =>
                      setEditor((s) =>
                        s && s.draft
                          ? { ...s, draft: { ...s.draft, prompt: e.target.value } }
                          : s,
                      )
                    }
                    rows={8}
                    className="resize-y rounded-md border border-border-subtle bg-surface-1 px-2 py-1.5 font-sans text-[11px] leading-relaxed text-text-muted focus:outline-none focus:ring-2 focus:ring-accent/50"
                  />
                </label>
                <Button
                  size="sm"
                  variant="primary"
                  disabled={saving || !draft.label.trim() || !draft.prompt.trim()}
                  onClick={handleSaveEditor}
                >
                  {saving
                    ? "Saving…"
                    : editor.editingId
                      ? "Save changes"
                      : "Save & select"}
                </Button>
              </div>
            )}
          </div>
        )}

        {/* ── Coaching arm ───────────────────────────────────────── */}
        <h2 className="mt-8 text-xs font-medium uppercase tracking-wide text-text-faint">
          Coaching
        </h2>
        <div className="mt-2 grid grid-cols-1 gap-2 sm:grid-cols-2">
          <button
            type="button"
            onClick={() => setCoached(true)}
            className={`rounded-lg border px-4 py-3 text-left transition-colors focus:outline-none focus:ring-2 focus:ring-accent/50 ${
              coached
                ? "border-accent/60 bg-accent/10"
                : "border-border-subtle bg-surface-1 hover:bg-surface-2"
            }`}
          >
            <div className="text-sm font-medium text-text-primary">Coached</div>
            <p className="mt-1 text-xs leading-relaxed text-text-muted">
              Live nudges and guidance fire during the roleplay, exactly like
              a coached real call.
            </p>
          </button>
          <button
            type="button"
            onClick={() => setCoached(false)}
            className={`rounded-lg border px-4 py-3 text-left transition-colors focus:outline-none focus:ring-2 focus:ring-accent/50 ${
              !coached
                ? "border-accent/60 bg-accent/10"
                : "border-border-subtle bg-surface-1 hover:bg-surface-2"
            }`}
          >
            <div className="text-sm font-medium text-text-primary">
              Uncoached
            </div>
            <p className="mt-1 text-xs leading-relaxed text-text-muted">
              No live coaching — just you and them, like the real thing. You
              still get the full report afterward.
            </p>
          </button>
        </div>

        {/* The specific call being rehearsed. Feeds the counterpart (which
            situation it plays) and, on the coached arm, the coach. */}
        <div className="mt-6 w-full text-left">
          <label
            htmlFor="practice-scenario"
            className="text-[11px] uppercase tracking-wider text-text-faint"
          >
            What are you rehearsing for? (optional)
          </label>
          <textarea
            id="practice-scenario"
            value={scenario}
            onChange={(e) => setScenario(e.target.value)}
            rows={3}
            maxLength={2000}
            placeholder="Third call with a mid-market logistics buyer. They went quiet after I sent pricing. I want to get to a pilot decision."
            className="mt-2 w-full resize-none rounded-lg border border-border-subtle bg-surface-1 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent/60 focus:outline-none"
          />
          <p className="mt-1.5 text-[11px] leading-relaxed text-text-faint">
            Sets the situation your counterpart is in, and what your coach
            watches for.{" "}
            {mode.kind === "builtin" && mode.id === "discovery" ? (
              <>
                On a discovery call they still won&rsquo;t know your product,
                whatever the scenario says &mdash; a subject who&rsquo;s seen it
                stops behaving like one.
              </>
            ) : (
              <>Prior contact you describe here is treated as having happened.</>
            )}
          </p>
        </div>

        {/* Headphones strongly recommended: on speakers the counterpart's
            voice re-enters the mic; the echo ladder handles it, but
            headphones make turn-taking crisper. */}
        <div className="mt-6 flex w-full items-start gap-3 rounded-lg border border-border-subtle bg-surface-1 px-4 py-3 text-left">
          <Headphones size={16} className="mt-0.5 shrink-0 text-text-muted" />
          <p className="text-xs leading-relaxed text-text-muted">
            Headphones recommended. On speakers the counterpart can hear
            itself through your mic — it&apos;ll cope, but turn-taking is
            crisper on headphones.
          </p>
        </div>

        <div className="mt-8 self-center">
          <Button
            size="lg"
            variant="primary"
            disabled={starting || !personaId}
            onClick={handleStart}
          >
            {starting ? "Starting…" : "Start practice"}
          </Button>
        </div>

        {error && (
          <p className="mt-4 text-center text-xs leading-relaxed text-signal-warn">
            {error}
          </p>
        )}
      </motion.div>
    </div>
  );
}
