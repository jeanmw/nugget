import { useEffect, useState } from "react";
import {
  draftFollowupEmail,
  getEmailDraft,
  saveEmailDraft,
  type FollowupEmailDraft,
  type FollowupEmailKind,
} from "@/lib/ipc";
import type { Audit, SessionModeWire } from "@/lib/types";
import Button from "@/components/Button";
import Card from "@/components/Card";

interface FollowupEmailSectionProps {
  sessionId: string;
  /** Next steps from the call summary. When non-empty, defaults to "address_next_steps". */
  nextSteps?: string[];
  /** Wire-format mode string from SessionDetail. The component only
   *  needs to branch on the "sales" string for its kind-options; deeper
   *  custom-mode awareness isn't needed here. */
  mode?: SessionModeWire;
  audit?: Audit | null;
}

const DISCOVERY_KIND_OPTIONS: Array<{ value: FollowupEmailKind; label: string }> = [
  { value: "address_next_steps", label: "Address next steps" },
  { value: "simple_thanks", label: "Simple thanks" },
  { value: "intro_request", label: "Intro request" },
  { value: "follow_up_info", label: "Send info / recap" },
  { value: "follow_up_call", label: "Book a follow-up call" },
  { value: "custom", label: "Something else" },
];

const SALES_KIND_OPTIONS: Array<{ value: FollowupEmailKind; label: string }> = [
  { value: "next_step_confirm", label: "Confirm next step" },
  { value: "surface_missed_element", label: "Surface missed element" },
  { value: "recap_reframe", label: "Recap & reframe" },
  { value: "champion_enablement", label: "Champion enablement" },
  { value: "cool_clean_exit", label: "Clean exit" },
  { value: "custom", label: "Something else" },
];

const FUNDRAISING_KIND_OPTIONS: Array<{ value: FollowupEmailKind; label: string }> = [
  { value: "concrete_next_step", label: "Propose next step" },
  { value: "send_requested_materials", label: "Send requested materials" },
  { value: "push_for_decision", label: "Push for decision" },
  { value: "address_objections", label: "Address objections" },
  { value: "thank_and_step_away", label: "Clean exit" },
  { value: "something_else", label: "Something else" },
];

/** Copy-paste-ready follow-up email, generated on demand from the call
 *  transcript + context. No persistence — user edits locally and
 *  copies into their email client. One LLM call per "Draft" click. */
function salesDefaultKind(audit?: Audit | null, nextSteps?: string[]): FollowupEmailKind {
  if (!audit || audit.mode !== "sales") return "next_step_confirm";
  if (audit.nextStepCaptured.captured) return "next_step_confirm";
  if (audit.followupEmailContext.suggestedFollowupType === "surface_a_missed_element")
    return "surface_missed_element";
  if ((nextSteps?.length ?? 0) > 0) return "next_step_confirm";
  return "recap_reframe";
}

function fundraisingDefaultKind(audit?: Audit | null): FollowupEmailKind {
  if (!audit || audit.mode !== "fundraising") return "concrete_next_step";
  const ctx = audit.followupEmailContext;
  if (!ctx.nextStepCaptured) return "concrete_next_step";
  if (ctx.objectionsToAddress.length > 0) return "address_objections";
  if (ctx.specificMaterialsRequested.length > 0) return "send_requested_materials";
  if (ctx.meetingOutcomeRead === "lean_out") return "thank_and_step_away";
  const suggested = ctx.suggestedFollowupType;
  if (suggested === "concrete_next_step" || suggested === "send_requested_materials" ||
      suggested === "push_for_decision" || suggested === "address_objections" ||
      suggested === "thank_and_step_away") {
    return suggested;
  }
  return "concrete_next_step";
}

export default function FollowupEmailSection({
  sessionId,
  nextSteps,
  mode,
  audit,
}: FollowupEmailSectionProps): JSX.Element {
  // The email options follow the REPORT's frame, not the live session
  // mode: post-call classification can legally reroute a mis-moded call
  // (audit.mode ≠ wire mode), and the report is what the user just read.
  // Fall back to the wire mode while the audit is still loading; flex and
  // custom reports get the generic (discovery) set.
  const effectiveMode =
    audit?.mode === "sales" || audit?.mode === "fundraising"
      ? audit.mode
      : audit !== null && audit !== undefined
        ? "discovery"
        : mode;
  const kindOptions = effectiveMode === "sales"
    ? SALES_KIND_OPTIONS
    : effectiveMode === "fundraising"
      ? FUNDRAISING_KIND_OPTIONS
      : DISCOVERY_KIND_OPTIONS;
  const defaultKind = effectiveMode === "sales"
    ? salesDefaultKind(audit, nextSteps)
    : effectiveMode === "fundraising"
      ? fundraisingDefaultKind(audit)
      : (nextSteps?.length ?? 0) > 0 ? "address_next_steps" : "follow_up_call";
  const [kind, setKind] = useState<FollowupEmailKind>(defaultKind);
  // Once the user explicitly clicks a type or drafts an email, lock the selection
  // so the audit-landing useEffect can't overwrite it.
  const [userTouchedKind, setUserTouchedKind] = useState(false);

  // Update the default when the audit loads asynchronously (nextSteps arrives after mount),
  // but only if the user hasn't made an explicit choice yet.
  useEffect(() => {
    if (userTouchedKind) return;
    if (effectiveMode === "fundraising" && audit?.mode === "fundraising") {
      setKind(fundraisingDefaultKind(audit));
    } else if (effectiveMode !== "fundraising" && nextSteps !== undefined) {
      setKind((nextSteps.length > 0) ? "address_next_steps" : "follow_up_call");
    }
  }, [nextSteps, userTouchedKind, effectiveMode, audit]);
  const [customIntent, setCustomIntent] = useState("");
  const [draft, setDraft] = useState<FollowupEmailDraft | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // On mount, hydrate from the most-recent saved draft for this session.
  useEffect(() => {
    getEmailDraft(sessionId)
      .then((saved) => {
        if (!saved) return;
        setDraft({ subject: saved.subject, body: saved.body });
        setKind(saved.kind);
        setUserTouchedKind(true);
      })
      .catch(() => {
        // No saved draft or unreadable — start with empty state.
      });
  }, [sessionId]);
  const [copiedSubject, setCopiedSubject] = useState(false);
  const [copiedBody, setCopiedBody] = useState(false);

  const kindNeedsIntent = kind === "custom" || kind === "something_else";
  const customIntentReady =
    !kindNeedsIntent || customIntent.trim().length >= 8;

  async function handleDraft(): Promise<void> {
    if (loading) return;
    if (!customIntentReady) return;
    setUserTouchedKind(true);
    setLoading(true);
    setError(null);
    try {
      const result = await draftFollowupEmail(
        sessionId,
        kind,
        kindNeedsIntent ? customIntent.trim() : undefined,
      );
      setDraft(result);
      // Fire-and-forget persistence. Don't block the UI on the save.
      saveEmailDraft(sessionId, kind, result.subject, result.body).catch((e) => {
        console.error("[email draft] save failed:", e);
      });
    } catch (e) {
      const msg = String(e);
      // Friendly message for model parse failures; don't surface raw response.
      if (msg.includes("email_parse_failure")) {
        console.error("[email parse] failed:", msg);
        setError("Couldn't draft email — the model returned an unexpected format. Click Regenerate to try again.");
      } else {
        setError(msg);
      }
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
    <section>
      <div className="mb-4 text-xs uppercase tracking-[0.16em] text-text-faint">
        Email draft
      </div>
      <p className="mb-4 text-sm text-text-muted">
        Pick a follow-up type and Nugget will draft a short email grounded
        in what actually happened on the call.
      </p>

      <Card>
        <div className="flex flex-col gap-4 px-6 py-5">
          <div>
            <label className="text-[10px] uppercase tracking-[0.14em] text-text-faint">
              Follow-up type
            </label>
            <div className="mt-2 flex flex-wrap gap-2">
              {kindOptions.map((opt) => (
                <button
                  key={opt.value}
                  type="button"
                  onClick={() => { setKind(opt.value); setUserTouchedKind(true); }}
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
