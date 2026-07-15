import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import { motion } from "framer-motion";
import { Headphones, Plus } from "lucide-react";
import Button from "@/components/Button";
import {
  compilePracticePersona,
  getPracticeDefaultArm,
  listCustomModes,
  listPracticeArchetypes,
  listPracticePersonas,
  savePracticePersona,
  startPracticeSession,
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
  { mode: GENERAL_MODE, emoji: "🎧", title: "General" },
];

/**
 * Practice Mode setup (Pass 2): pick the coach mode (any builtin or
 * custom), the counterpart persona (archetype cards, saved personas, or
 * describe-your-own → compiler), and the coached/uncoached arm — two
 * explicit cards whose pre-selection is counterbalanced per install.
 */
export default function Practice(): JSX.Element {
  const navigate = useNavigate();
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [mode, setMode] = useState<SessionMode>(FUNDRAISING_MODE);
  const [customModes, setCustomModes] = useState<CustomMode[]>([]);
  const [archetypes, setArchetypes] = useState<PracticePersona[]>([]);
  const [personas, setPersonas] = useState<PracticePersona[]>([]);
  const [personaId, setPersonaId] = useState<string>(
    "builtin:skeptical-seed-vc",
  );
  const [coached, setCoached] = useState<boolean>(true);

  // Create-your-own persona flow (mirrors the ModeEditor compile flow:
  // describe → compile → preview → save & use).
  const [creating, setCreating] = useState(false);
  const [description, setDescription] = useState("");
  const [compiling, setCompiling] = useState(false);
  const [compiled, setCompiled] = useState<CompiledPersona | null>(null);
  const [saving, setSaving] = useState(false);
  const [compileError, setCompileError] = useState<string | null>(null);

  useEffect(() => {
    listPracticeArchetypes().then(setArchetypes).catch(() => setArchetypes([]));
    listPracticePersonas().then(setPersonas).catch(() => setPersonas([]));
    listCustomModes().then(setCustomModes).catch(() => setCustomModes([]));
    getPracticeDefaultArm()
      .then((arm) => setCoached(arm === "coached"))
      .catch(() => setCoached(true));
  }, []);

  const modeWire = sessionModeToWire(mode);

  // Archetypes suggested for the selected mode float to the front; every
  // persona stays selectable under every mode (the meeting frame keeps
  // the pairing coherent).
  const orderedPersonas = useMemo(() => {
    const suggested = archetypes.filter((p) =>
      p.suggested_modes.includes(modeWire),
    );
    const rest = archetypes.filter(
      (p) => !p.suggested_modes.includes(modeWire),
    );
    return [...suggested, ...rest, ...personas];
  }, [archetypes, personas, modeWire]);

  function selectMode(next: SessionMode): void {
    setMode(next);
    // Snap the persona to the new mode's suggested archetype unless the
    // user already picked a persona that suits it (or authored one).
    const current = orderedPersonas.find((p) => p.id === personaId);
    const currentSuits =
      current &&
      (!current.id.startsWith("builtin:") ||
        current.suggested_modes.includes(sessionModeToWire(next)));
    if (!currentSuits) {
      const suggestion = archetypes.find((p) =>
        p.suggested_modes.includes(sessionModeToWire(next)),
      );
      if (suggestion) setPersonaId(suggestion.id);
    }
  }

  async function handleCompile(): Promise<void> {
    const trimmed = description.trim();
    if (!trimmed || compiling) return;
    setCompiling(true);
    setCompileError(null);
    setCompiled(null);
    try {
      setCompiled(await compilePracticePersona(trimmed));
    } catch (e) {
      setCompileError(String(e));
    } finally {
      setCompiling(false);
    }
  }

  async function handleSavePersona(): Promise<void> {
    if (!compiled || saving) return;
    setSaving(true);
    setCompileError(null);
    try {
      const saved = await savePracticePersona(compiled, description.trim());
      setPersonas((prev) => [...prev, saved]);
      setPersonaId(saved.id);
      setCreating(false);
      setDescription("");
      setCompiled(null);
    } catch (e) {
      setCompileError(String(e));
    } finally {
      setSaving(false);
    }
  }

  async function handleStart(): Promise<void> {
    if (starting) return;
    setStarting(true);
    setError(null);
    try {
      const sid = await startPracticeSession({ mode, personaId, coached });
      navigate(
        `/session/live?sid=${encodeURIComponent(sid)}&practice=1${coached ? "" : "&coached=0"}`,
      );
    } catch (e) {
      setStarting(false);
      setError(String(e));
      console.error("Failed to start practice session:", e);
    }
  }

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
                onClick={() => selectMode(chip.mode)}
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
                onClick={() => selectMode(cmMode)}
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
        </div>

        {/* ── Counterpart persona ────────────────────────────────── */}
        <h2 className="mt-8 text-xs font-medium uppercase tracking-wide text-text-faint">
          Who you&apos;re talking to
        </h2>
        <div className="mt-2 grid grid-cols-1 gap-2 sm:grid-cols-2">
          {orderedPersonas.map((p) => {
            const selected = personaId === p.id;
            const suggested =
              p.id.startsWith("builtin:") &&
              p.suggested_modes.includes(modeWire);
            return (
              <button
                key={p.id}
                type="button"
                onClick={() => setPersonaId(p.id)}
                className={`rounded-lg border px-4 py-3 text-left transition-colors focus:outline-none focus:ring-2 focus:ring-accent/50 ${
                  selected
                    ? "border-accent/60 bg-accent/10"
                    : "border-border-subtle bg-surface-1 hover:bg-surface-2"
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="text-sm font-medium text-text-primary">
                    {p.label}
                  </span>
                  {suggested && (
                    <span className="shrink-0 rounded-full bg-surface-2 px-2 py-0.5 text-[10px] text-text-faint">
                      Suggested
                    </span>
                  )}
                  {!p.id.startsWith("builtin:") && (
                    <span className="shrink-0 rounded-full bg-surface-2 px-2 py-0.5 text-[10px] text-text-faint">
                      Yours
                    </span>
                  )}
                </div>
                <p className="mt-1 text-xs leading-relaxed text-text-muted">
                  {p.role}
                </p>
              </button>
            );
          })}

          {!creating && (
            <button
              type="button"
              onClick={() => setCreating(true)}
              className="flex items-center justify-center gap-2 rounded-lg border border-dashed border-border-subtle px-4 py-3 text-xs text-text-muted transition-colors hover:bg-surface-2 hover:text-text-primary"
            >
              <Plus size={14} />
              <span>Create your own</span>
            </button>
          )}
        </div>

        {creating && (
          <div className="mt-3 rounded-lg border border-border-subtle bg-surface-1 p-4">
            <label className="text-xs font-medium text-text-primary">
              Describe the person you want to rehearse with
            </label>
            <textarea
              value={description}
              onChange={(e) => setDescription(e.target.value)}
              rows={3}
              placeholder="e.g. A skeptical CFO at a mid-market manufacturer who has killed a dozen software purchases this year and never reveals budget on a first call…"
              className="mt-2 w-full resize-none rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:outline-none focus:ring-2 focus:ring-accent/50"
            />
            <div className="mt-2 flex items-center gap-2">
              <Button
                size="sm"
                variant="primary"
                disabled={compiling || !description.trim()}
                onClick={handleCompile}
              >
                {compiling ? "Compiling…" : compiled ? "Re-compile" : "Compile"}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => {
                  setCreating(false);
                  setCompiled(null);
                  setCompileError(null);
                }}
              >
                Cancel
              </Button>
            </div>
            {compileError && (
              <p className="mt-2 text-xs text-signal-warn">{compileError}</p>
            )}
            {compiled && (
              <div className="mt-3 rounded-md border border-border-subtle bg-surface-0 p-3">
                <div className="text-sm font-medium text-text-primary">
                  {compiled.label}
                </div>
                <p className="mt-0.5 text-xs text-text-muted">{compiled.role}</p>
                <pre className="mt-2 max-h-40 overflow-y-auto whitespace-pre-wrap font-sans text-[11px] leading-relaxed text-text-muted">
                  {compiled.prompt}
                </pre>
                <div className="mt-2">
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={saving}
                    onClick={handleSavePersona}
                  >
                    {saving ? "Saving…" : "Save & select"}
                  </Button>
                </div>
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
            disabled={starting}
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
