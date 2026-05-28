import type {
  MethodologyRule,
  RuleExample,
  RuleFamily,
} from "@/lib/types";

const RULE_FAMILIES: { value: RuleFamily; label: string }[] = [
  { value: "stop-and-redirect", label: "Stop and redirect" },
  { value: "test-the-signal", label: "Test the signal" },
  { value: "pin-to-past", label: "Pin to past" },
  { value: "proactive", label: "Proactive" },
  { value: "commercial-action", label: "Commercial action" },
  { value: "re-anchor", label: "Re-anchor" },
];

interface RuleCardEditorProps {
  rule: MethodologyRule;
  index: number;
  total: number;
  onChange: (next: MethodologyRule) => void;
  onDelete: () => void;
  onMoveUp: () => void;
  onMoveDown: () => void;
}

export default function RuleCardEditor({
  rule,
  index,
  total,
  onChange,
  onDelete,
  onMoveUp,
  onMoveDown,
}: RuleCardEditorProps): JSX.Element {
  function update<K extends keyof MethodologyRule>(
    key: K,
    value: MethodologyRule[K],
  ): void {
    onChange({ ...rule, [key]: value });
  }

  function updateExample(i: number, patch: Partial<RuleExample>): void {
    const next = rule.examples.map((ex, j) =>
      j === i ? { ...ex, ...patch } : ex,
    );
    update("examples", next);
  }

  function addExample(): void {
    update("examples", [
      ...rule.examples,
      { utterance: "", why_flagged: "" },
    ]);
  }

  function removeExample(i: number): void {
    update(
      "examples",
      rule.examples.filter((_, j) => j !== i),
    );
  }

  return (
    <div className="rounded-md border border-border-subtle bg-surface-0 px-4 py-3 text-xs">
      <div className="flex items-start justify-between gap-3">
        <div className="flex items-center gap-2 text-text-faint">
          <span className="font-mono text-[10px] uppercase tracking-wider">
            {rule.id}
          </span>
        </div>
        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={onMoveUp}
            disabled={index === 0}
            aria-label="Move rule up"
            className="rounded px-2 py-1 text-text-faint hover:bg-surface-2 hover:text-text-primary disabled:opacity-30"
          >
            ↑
          </button>
          <button
            type="button"
            onClick={onMoveDown}
            disabled={index === total - 1}
            aria-label="Move rule down"
            className="rounded px-2 py-1 text-text-faint hover:bg-surface-2 hover:text-text-primary disabled:opacity-30"
          >
            ↓
          </button>
          <button
            type="button"
            onClick={onDelete}
            aria-label="Delete rule"
            className="rounded px-2 py-1 text-text-faint hover:bg-signal-critical/10 hover:text-signal-critical"
          >
            Delete
          </button>
        </div>
      </div>

      <div className="mt-2 grid grid-cols-[64px_1fr_1fr] gap-2">
        <div>
          <label className="text-[10px] uppercase tracking-wider text-text-faint">
            Emoji
          </label>
          <input
            type="text"
            value={rule.emoji_default}
            onChange={(e) => update("emoji_default", e.target.value)}
            maxLength={4}
            className="mt-1 w-full rounded-md border border-border-subtle bg-surface-1 px-2 py-1.5 text-center text-base focus:border-accent focus:outline-none"
          />
        </div>
        <div>
          <label className="text-[10px] uppercase tracking-wider text-text-faint">
            Name
          </label>
          <input
            type="text"
            value={rule.name}
            onChange={(e) => update("name", e.target.value)}
            maxLength={120}
            className="mt-1 w-full rounded-md border border-border-subtle bg-surface-1 px-2 py-1.5 text-sm text-text-primary focus:border-accent focus:outline-none"
          />
        </div>
        <div>
          <label className="text-[10px] uppercase tracking-wider text-text-faint">
            Family
          </label>
          <select
            value={rule.family}
            onChange={(e) => update("family", e.target.value as RuleFamily)}
            className="mt-1 w-full rounded-md border border-border-subtle bg-surface-1 px-2 py-1.5 text-sm text-text-primary focus:border-accent focus:outline-none"
          >
            {RULE_FAMILIES.map((f) => (
              <option key={f.value} value={f.value}>
                {f.label}
              </option>
            ))}
          </select>
        </div>
      </div>

      <div className="mt-3">
        <label className="text-[10px] uppercase tracking-wider text-text-faint">
          Trigger
        </label>
        <p className="mt-0.5 text-[11px] text-text-faint">
          What pattern in the conversation fires this rule?
        </p>
        <textarea
          value={rule.trigger}
          onChange={(e) => update("trigger", e.target.value)}
          rows={2}
          maxLength={600}
          className="mt-1 w-full resize-y rounded-md border border-border-subtle bg-surface-1 px-2 py-1.5 text-sm text-text-primary focus:border-accent focus:outline-none"
        />
      </div>

      <div className="mt-3">
        <label className="text-[10px] uppercase tracking-wider text-text-faint">
          Nudge action
        </label>
        <p className="mt-0.5 text-[11px] text-text-faint">
          What should the founder do when this fires?
        </p>
        <input
          type="text"
          value={rule.nudge_action}
          onChange={(e) => update("nudge_action", e.target.value)}
          maxLength={200}
          className="mt-1 w-full rounded-md border border-border-subtle bg-surface-1 px-2 py-1.5 text-sm text-text-primary focus:border-accent focus:outline-none"
        />
      </div>

      <div className="mt-3">
        <div className="flex items-center justify-between">
          <label className="text-[10px] uppercase tracking-wider text-text-faint">
            Examples
          </label>
          <button
            type="button"
            onClick={addExample}
            className="rounded px-2 py-0.5 text-[11px] text-text-faint hover:bg-surface-2 hover:text-text-primary"
          >
            + Add example
          </button>
        </div>
        {rule.examples.length === 0 ? (
          <p className="mt-1 text-[11px] text-text-faint italic">
            No examples yet. Examples teach the coach what to look for.
          </p>
        ) : (
          <ul className="mt-1 space-y-2">
            {rule.examples.map((ex, i) => (
              <li
                key={i}
                className="rounded-md border border-border-subtle bg-surface-1 px-2 py-1.5"
              >
                <div className="flex items-start gap-2">
                  <div className="flex-1 space-y-1">
                    <input
                      type="text"
                      value={ex.utterance}
                      onChange={(e) =>
                        updateExample(i, { utterance: e.target.value })
                      }
                      placeholder="Utterance (what someone says)"
                      maxLength={240}
                      className="w-full rounded border border-border-subtle bg-surface-0 px-2 py-1 text-xs text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                    />
                    <input
                      type="text"
                      value={ex.why_flagged}
                      onChange={(e) =>
                        updateExample(i, { why_flagged: e.target.value })
                      }
                      placeholder="Why this flags the rule"
                      maxLength={240}
                      className="w-full rounded border border-border-subtle bg-surface-0 px-2 py-1 text-xs text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                    />
                  </div>
                  <button
                    type="button"
                    onClick={() => removeExample(i)}
                    aria-label="Remove example"
                    className="rounded px-2 py-1 text-[11px] text-text-faint hover:bg-signal-critical/10 hover:text-signal-critical"
                  >
                    ×
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}
