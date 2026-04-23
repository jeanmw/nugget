import { useState } from "react";
import {
  draftFollowupEmail,
  type FollowupEmailDraft,
  type FollowupEmailKind,
} from "@/lib/ipc";
import Button from "@/components/Button";
import Card from "@/components/Card";

interface FollowupEmailSectionProps {
  sessionId: string;
}

const KIND_OPTIONS: Array<{ value: FollowupEmailKind; label: string }> = [
  { value: "simple_thanks", label: "Simple thanks" },
  { value: "intro_request", label: "Intro request" },
  { value: "follow_up_info", label: "Send info / recap" },
  { value: "follow_up_call", label: "Book a follow-up call" },
  { value: "custom", label: "Something else" },
];

/** Copy-paste-ready follow-up email, generated on demand from the call
 *  transcript + context. No persistence — user edits locally and
 *  copies into their email client. One LLM call per "Draft" click. */
export default function FollowupEmailSection({
  sessionId,
}: FollowupEmailSectionProps): JSX.Element {
  const [kind, setKind] = useState<FollowupEmailKind>("simple_thanks");
  const [customIntent, setCustomIntent] = useState("");
  const [draft, setDraft] = useState<FollowupEmailDraft | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copiedSubject, setCopiedSubject] = useState(false);
  const [copiedBody, setCopiedBody] = useState(false);

  const kindNeedsIntent = kind === "custom";
  const customIntentReady =
    !kindNeedsIntent || customIntent.trim().length >= 8;

  async function handleDraft(): Promise<void> {
    if (loading) return;
    if (!customIntentReady) return;
    setLoading(true);
    setError(null);
    try {
      const result = await draftFollowupEmail(
        sessionId,
        kind,
        kindNeedsIntent ? customIntent.trim() : undefined,
      );
      setDraft(result);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  async function copyText(
    text: string,
    which: "subject" | "body",
  ): Promise<void> {
    try {
      await navigator.clipboard.writeText(text);
      if (which === "subject") {
        setCopiedSubject(true);
        setTimeout(() => setCopiedSubject(false), 1500);
      } else {
        setCopiedBody(true);
        setTimeout(() => setCopiedBody(false), 1500);
      }
    } catch {
      setError("Couldn't access the clipboard.");
    }
  }

  return (
    <section className="mt-20">
      <div className="mb-6 text-xs uppercase tracking-[0.16em] text-text-faint">
        Follow-up email
      </div>
      <p className="mb-4 text-sm text-text-muted">
        Optional. Pick a kind and Discovery will draft a short email
        grounded in what actually happened on the call. Edit it, then
        copy into your email client.
      </p>

      <Card>
        <div className="flex flex-col gap-4 px-6 py-5">
          <div>
            <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
              Kind
            </label>
            <div className="mt-2 flex flex-wrap gap-2">
              {KIND_OPTIONS.map((opt) => (
                <button
                  key={opt.value}
                  type="button"
                  onClick={() => setKind(opt.value)}
                  className={`rounded-md border px-3 py-1.5 text-xs transition-colors ${
                    kind === opt.value
                      ? "border-accent bg-accent/10 text-accent"
                      : "border-border-subtle text-text-muted hover:border-text-faint"
                  }`}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>

          {kindNeedsIntent && (
            <div>
              <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                What kind of email? Describe the intent.
              </label>
              <textarea
                value={customIntent}
                onChange={(e) => setCustomIntent(e.target.value)}
                placeholder="e.g. Ask if they can share the dashboard screenshot we talked about, plus send over the two bulletpoints on pricing."
                rows={3}
                maxLength={500}
                className="mt-1 w-full resize-y rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
              />
            </div>
          )}

          <div className="flex items-center gap-3">
            <Button
              size="sm"
              variant="primary"
              onClick={() => void handleDraft()}
              disabled={loading || !customIntentReady}
            >
              {loading
                ? "Drafting…"
                : draft
                  ? "Regenerate"
                  : "Draft email"}
            </Button>
            {error && (
              <span className="text-xs text-signal-error">{error}</span>
            )}
          </div>

          {draft && (
            <div className="mt-2 flex flex-col gap-3 border-t border-border-subtle pt-4">
              <div>
                <div className="flex items-center justify-between">
                  <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                    Subject
                  </label>
                  <button
                    type="button"
                    onClick={() => void copyText(draft.subject, "subject")}
                    className="text-[11px] text-accent transition-opacity hover:opacity-80"
                  >
                    {copiedSubject ? "Copied" : "Copy"}
                  </button>
                </div>
                <input
                  type="text"
                  value={draft.subject}
                  onChange={(e) =>
                    setDraft({ ...draft, subject: e.target.value })
                  }
                  className="mt-1 w-full rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary focus:border-accent focus:outline-none"
                />
              </div>

              <div>
                <div className="flex items-center justify-between">
                  <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
                    Body
                  </label>
                  <button
                    type="button"
                    onClick={() => void copyText(draft.body, "body")}
                    className="text-[11px] text-accent transition-opacity hover:opacity-80"
                  >
                    {copiedBody ? "Copied" : "Copy"}
                  </button>
                </div>
                <textarea
                  value={draft.body}
                  onChange={(e) =>
                    setDraft({ ...draft, body: e.target.value })
                  }
                  rows={12}
                  className="mt-1 w-full resize-y rounded-md border border-border-subtle bg-surface-0 px-3 py-2 font-mono text-xs leading-relaxed text-text-primary focus:border-accent focus:outline-none"
                />
              </div>
            </div>
          )}
        </div>
      </Card>
    </section>
  );
}
