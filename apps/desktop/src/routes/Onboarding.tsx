import { motion } from "framer-motion";
import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import Button from "@/components/Button";
import Card from "@/components/Card";
import InfoTooltip from "@/components/InfoTooltip";
import {
  getSettings,
  markOnboardingComplete,
  recordOnboardingFounderContext,
  requestOnboardingPermissions,
  updateSettings,
  type OnboardingPermissionStatus,
  type PermissionResult,
} from "@/lib/ipc";

type Step =
  | "live"
  | "founder"
  | "ask"
  | "coaches"
  | "privacy"
  | "permissions"
  | "disclosure";

// "About you" sits second on purpose: it's the only step that asks for input,
// so it lands before click-through fatigue — but after "How it works", or
// "tell your coach about yourself" has no motivation yet.
const STEPS: { id: Step; label: string }[] = [
  { id: "live", label: "How it works" },
  { id: "founder", label: "About you" },
  { id: "ask", label: "Ask" },
  { id: "coaches", label: "Coaches" },
  { id: "privacy", label: "Privacy" },
  { id: "permissions", label: "Permissions" },
  { id: "disclosure", label: "Consent" },
];

/** Mirror the caps Settings.tsx uses — the same fields, two entry points. */
const FOUNDER_CONTEXT_MAX = 4000;
const FOUNDER_NAME_MAX = 60;
const FOUNDER_WEBSITE_MAX = 200;

/** localStorage flag — presence (any value) means the user has finished
 *  onboarding at least once and shouldn't be auto-routed back to it on
 *  the next launch. Cleared manually via DevTools for re-runs. */
export const ONBOARDING_FLAG_KEY = "nugget.onboardingSeen";

const fadeSlideUp = {
  initial: { opacity: 0, y: 16 },
  animate: { opacity: 1, y: 0 },
  transition: { duration: 0.45, ease: "easeOut" },
};

/** One panel in the "How it works" three-part overview: a numbered kicker,
 *  a one-line description, and a screenshot. */
function HowItWorksPanel({
  n,
  title,
  blurb,
  src,
  alt,
}: {
  n: string;
  title: string;
  blurb: string;
  src: string;
  alt: string;
}): JSX.Element {
  return (
    <motion.div {...fadeSlideUp}>
      <div className="text-xs uppercase tracking-[0.16em] text-accent">
        {n} · {title}
      </div>
      <p className="mt-1.5 text-sm leading-relaxed text-text-muted">{blurb}</p>
      <img
        src={src}
        alt={alt}
        className="mt-3 block mx-auto max-w-full rounded-md border border-border-subtle"
      />
    </motion.div>
  );
}

/** One row in the permissions checklist. */
function PermissionRow({
  name,
  blurb,
  why,
  note,
  status,
  pending,
}: {
  name: string;
  blurb: React.ReactNode;
  why: string;
  note?: string;
  status: PermissionResult | null;
  pending: boolean;
}): JSX.Element {
  return (
    <div className="flex items-start justify-between gap-4 py-2 first:pt-0 last:pb-0">
      <div className="min-w-0 flex-1">
        <div className="flex items-center text-sm text-text-primary">
          {name}
          <InfoTooltip label={`Why ${name}?`} text={why} position="bottom" />
        </div>
        <div className="mt-0.5 text-xs text-text-faint">{blurb}</div>
        {note && (
          <div className="mt-0.5 text-[10px] text-text-faint">{note}</div>
        )}
      </div>
      <PermissionPill status={status} pending={pending} />
    </div>
  );
}

function PermissionPill({
  status,
  pending,
}: {
  status: PermissionResult | null;
  pending: boolean;
}): JSX.Element {
  if (pending) {
    return (
      <span className="inline-flex items-center gap-1.5 rounded-full bg-surface-2 px-2 py-0.5 text-[10px] font-medium text-text-faint">
        <span className="inline-flex h-2 w-2 animate-spin rounded-full border border-text-faint border-t-transparent" />
        Requesting…
      </span>
    );
  }
  if (status === null) {
    return (
      <span className="rounded-full bg-surface-2 px-2 py-0.5 text-[10px] font-medium text-text-faint">
        Not yet asked
      </span>
    );
  }
  const styles: Record<
    PermissionResult,
    { bg: string; text: string; label: string }
  > = {
    granted: {
      bg: "bg-signal-ok/15",
      text: "text-signal-ok",
      label: "Granted",
    },
    prompted: {
      bg: "bg-signal-warn/15",
      text: "text-signal-warn",
      label: "Check the prompt",
    },
    denied: {
      bg: "bg-signal-critical/15",
      text: "text-signal-critical",
      label: "Denied",
    },
    not_applicable: {
      bg: "bg-surface-2",
      text: "text-text-faint",
      label: "N/A",
    },
  };
  const s = styles[status];
  return (
    <span className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${s.bg} ${s.text}`}>
      {s.label}
    </span>
  );
}

export default function Onboarding(): JSX.Element {
  const navigate = useNavigate();
  const [step, setStep] = useState<Step>("live");

  const [permsRequesting, setPermsRequesting] = useState(false);
  const [permsStatus, setPermsStatus] =
    useState<OnboardingPermissionStatus | null>(null);
  const [permsError, setPermsError] = useState<string | null>(null);

  // About-you step. Same settings fields the Settings page edits — anyone who
  // already filled them in (or re-runs onboarding) sees their text prefilled.
  const [founderContext, setFounderContext] = useState("");
  const [founderName, setFounderName] = useState("");
  const [founderWebsite, setFounderWebsite] = useState("");
  const [founderSaving, setFounderSaving] = useState(false);
  useEffect(() => {
    getSettings()
      .then((raw) => {
        const s = raw as {
          founder?: {
            what_youre_working_on?: string | null;
            founder_name?: string | null;
            website?: string | null;
          };
        };
        if (s.founder?.what_youre_working_on) {
          setFounderContext(s.founder.what_youre_working_on);
        }
        if (s.founder?.founder_name) setFounderName(s.founder.founder_name);
        if (s.founder?.website) setFounderWebsite(s.founder.website);
      })
      .catch(() => {});
  }, []);
  async function handleFounderContinue(): Promise<void> {
    if (founderSaving) return;
    setFounderSaving(true);
    const trimmed = founderContext.trim();
    const name = founderName.trim();
    const website = founderWebsite.trim();
    try {
      // Settings merges patches deep, so sending both keys can't clobber
      // whichever one the user left alone.
      await updateSettings({
        founder: {
          what_youre_working_on: trimmed || null,
          founder_name: name || null,
          website: website || null,
        },
      });
    } catch (e) {
      console.error("Failed to save founder context:", e);
    } finally {
      setFounderSaving(false);
    }
    // Length-only telemetry; never block the stepper on it.
    void recordOnboardingFounderContext(trimmed.length, Boolean(name)).catch(
      () => {},
    );
    setStep("ask");
  }
  async function handleGrantPermissions(): Promise<void> {
    setPermsRequesting(true);
    setPermsError(null);
    try {
      const result = await requestOnboardingPermissions();
      setPermsStatus(result);
    } catch (e) {
      setPermsError(e instanceof Error ? e.message : String(e));
    } finally {
      setPermsRequesting(false);
    }
  }

  const currentIndex = STEPS.findIndex((s) => s.id === step);

  function finish(): void {
    try {
      window.localStorage.setItem(ONBOARDING_FLAG_KEY, String(Date.now()));
    } catch {
      /* localStorage unavailable — first-launch gating just won't persist */
    }
    // Fire-and-forget — don't let a telemetry hiccup block leaving onboarding.
    void markOnboardingComplete().catch(() => {});
    navigate("/");
  }

  return (
    <div className="min-h-screen bg-surface-0 px-10 py-12">
      <div className="mx-auto max-w-2xl">
        <div className="mb-10 flex flex-wrap items-center gap-x-3 gap-y-2 text-xs uppercase tracking-[0.16em] text-text-faint">
          {STEPS.map((s, i) => (
            <div key={s.id} className="flex items-center gap-3">
              <span
                className={
                  i === currentIndex
                    ? "text-text-primary"
                    : i < currentIndex
                      ? "text-text-muted"
                      : ""
                }
              >
                {s.label}
              </span>
              {i < STEPS.length - 1 ? (
                <span className="h-px w-6 bg-border-subtle" />
              ) : null}
            </div>
          ))}
        </div>

        {step === "live" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Nugget makes you better on your calls by letting you practice
              before, coaching you live, and grading you after.
            </h2>

            <div className="mt-8 space-y-6">
              <HowItWorksPanel
                n="1"
                title="Practice mode"
                blurb="Practice out loud against a lifelike AI persona that talks back with a real voice."
                src="/onboarding/practice-btn.png"
                alt="The Practice button in Nugget"
              />
              <HowItWorksPanel
                n="2"
                title="Live coaching"
                blurb="Specific, in-the-moment coaching tuned to the kind of call you're on."
                src="/onboarding/start-session-btn.png"
                alt="The Start session button in Nugget"
              />
              <HowItWorksPanel
                n="3"
                title="After the call"
                blurb="A transcript, a summary, and a coaching report on how you did."
                src="/onboarding/after-call.png"
                alt="Nugget's post-call tabs — summary, coaching report, transcript, and follow-up email"
              />
            </div>

            <div className="mt-8 flex gap-3">
              <Button onClick={() => setStep("founder")}>Continue</Button>
            </div>
          </Card>
        )}

        {step === "ask" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Ask Nugget questions about the conversation, live on the call or
              after.
            </h2>

            <motion.div className="mt-6" {...fadeSlideUp}>
              <img
                src="/onboarding/ask.png"
                alt="Ask Nugget panel showing a question and transcript-grounded answer"
                className="w-full rounded-lg border border-border-subtle"
              />
            </motion.div>

            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("founder")}>
                Back
              </Button>
              <Button onClick={() => setStep("coaches")}>Continue</Button>
            </div>
          </Card>
        )}

        {step === "coaches" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              A coach for every kind of call — use our pre-built coaches, build
              your own, or let Nugget auto-detect the right one.
            </h2>

            <motion.div className="mt-6 grid gap-6 sm:grid-cols-2" {...fadeSlideUp}>
              <div>
                <div className="text-xs uppercase tracking-[0.16em] text-accent">
                  Select a coach
                </div>
                <img
                  src="/onboarding/coach-selection.png"
                  alt="Nugget coach selector — Discovery, Sales, Fundraising, auto-detect, and custom coaches"
                  className="mt-3 w-full rounded-lg border border-border-subtle"
                />
              </div>
              <div>
                <div className="text-xs uppercase tracking-[0.16em] text-accent">
                  Create custom coach
                </div>
                <img
                  src="/onboarding/custom-modes.png"
                  alt="Nugget custom-mode editor for building your own coach from a description"
                  className="mt-3 w-full rounded-lg border border-border-subtle"
                />
              </div>
            </motion.div>

            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("ask")}>
                Back
              </Button>
              <Button onClick={() => setStep("privacy")}>Continue</Button>
            </div>
          </Card>
        )}

        {step === "founder" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Tell your coach what you&rsquo;re working on.
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              A few sentences about what you&rsquo;re building and who
              it&rsquo;s for. Nugget adds this to the coach on every call, so it
              recognizes your jargon instead of nudging you to explain it. It
              lives in your local settings and rides along with the coaching
              prompts during a call, the same as your transcript — edit or clear
              it anytime in Settings.
            </p>

            <motion.div {...fadeSlideUp}>
              <label
                htmlFor="founder-name"
                className="mt-6 block text-[11px] uppercase tracking-wider text-text-faint"
              >
                Your name
              </label>
              <input
                id="founder-name"
                type="text"
                value={founderName}
                onChange={(e) => setFounderName(e.target.value)}
                maxLength={FOUNDER_NAME_MAX}
                placeholder="First name is fine"
                className="mt-2 w-full rounded-lg border border-border-subtle bg-surface-1 px-4 py-2.5 text-sm text-text-primary placeholder:text-text-faint focus:border-accent/60 focus:outline-none"
              />
              <p className="mt-2 text-xs text-text-faint">
                Used to sign off the follow-up emails Nugget drafts for you.
              </p>

              <label
                htmlFor="founder-context"
                className="mt-6 block text-[11px] uppercase tracking-wider text-text-faint"
              >
                What you&rsquo;re working on
              </label>
              <textarea
                id="founder-context"
                value={founderContext}
                onChange={(e) => setFounderContext(e.target.value)}
                rows={5}
                maxLength={FOUNDER_CONTEXT_MAX}
                placeholder="e.g. Nugget — a desktop app that coaches founders live during customer interviews. Talking to seed-stage founders who run a few discovery calls a week. Trying to learn whether the live nudges actually change how a call goes, or whether the post-call report is the real value…"
                className="mt-2 w-full resize-none rounded-lg border border-border-subtle bg-surface-1 px-4 py-3 text-sm leading-relaxed text-text-primary placeholder:text-text-faint focus:border-accent/60 focus:outline-none"
              />
              <p className="mt-2 text-xs text-text-faint">
                what you&rsquo;re building · who you talk to · what you&rsquo;re
                trying to learn
              </p>

              <label
                htmlFor="founder-website"
                className="mt-6 block text-[11px] uppercase tracking-wider text-text-faint"
              >
                Your company or product website
              </label>
              <input
                id="founder-website"
                type="text"
                value={founderWebsite}
                onChange={(e) => setFounderWebsite(e.target.value)}
                maxLength={FOUNDER_WEBSITE_MAX}
                placeholder="nugget.rocks"
                className="mt-2 w-full rounded-lg border border-border-subtle bg-surface-1 px-4 py-2.5 text-sm text-text-primary placeholder:text-text-faint focus:border-accent/60 focus:outline-none"
              />
              <p className="mt-2 text-xs text-text-faint">
                Lets Nugget recognise your own domain, so calls with teammates
                aren&rsquo;t filed as calls with a customer. Only the domain is
                used &mdash; this page is never fetched, so the box above is
                what reaches the coach. (Links you attach to a specific call
                <em>are</em> fetched.)
              </p>
            </motion.div>

            <div className="mt-8 flex items-center gap-3">
              <Button variant="ghost" onClick={() => setStep("live")}>
                Back
              </Button>
              <Button disabled={founderSaving} onClick={() => void handleFounderContinue()}>
                {founderSaving
                  ? "Saving…"
                  : founderContext.trim() || founderName.trim() || founderWebsite.trim()
                    ? "Save and continue"
                    : "Skip for now"}
              </Button>
            </div>
          </Card>
        )}

        {step === "privacy" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Your Call Content Stays On Your Device
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              Nugget is built so the substance of your calls lives with you,
              not with us.
            </p>

            <div className="mt-6 space-y-3">
              <div className="rounded-lg border border-border-subtle bg-surface-1 p-5">
                <div className="text-sm font-medium text-text-primary">
                  On your device, not ours
                </div>
                <p className="mt-1.5 text-xs leading-relaxed text-text-muted">
                  Transcripts, nudges, and post-call reports are saved locally
                  on your device, not ours.
                </p>
              </div>
              <div className="rounded-lg border border-border-subtle bg-surface-1 p-5">
                <div className="text-sm font-medium text-text-primary">
                  Streamed live, designed not to be retained
                </div>
                <p className="mt-1.5 text-xs leading-relaxed text-text-muted">
                  To transcribe and coach you in the moment, audio and
                  transcript snippets are sent securely to our transcription
                  and AI providers. Our relay isn&rsquo;t designed to log or
                  retain that content, and we don&rsquo;t use it to train AI
                  models.
                </p>
              </div>
              <div className="rounded-lg border border-border-subtle bg-surface-1 p-5">
                <div className="text-sm font-medium text-text-primary">
                  Shared only when you choose
                </div>
                <p className="mt-1.5 text-xs leading-relaxed text-text-muted">
                  Nothing leaves your device unless you choose to share it. We
                  collect anonymous usage stats &mdash; never transcript,
                  nudge, or report content &mdash; and may create de-identified
                  data from your usage to improve Nugget. You can opt out of
                  either.
                </p>
              </div>
            </div>

            <p className="mt-4 text-xs leading-relaxed text-text-faint">
              Full details are in the Terms &amp; Privacy Policy you accepted
              on first launch.
            </p>

            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("coaches")}>
                Back
              </Button>
              <Button onClick={() => setStep("permissions")}>Continue</Button>
            </div>
          </Card>
        )}

        {step === "permissions" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Grant System Permissions
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              Nugget needs microphone access and system audio capture to
              record both sides of your call, plus notifications so it can
              alert you when a meeting starts or stops. Your call content
              stays on your device.
            </p>

            <div className="mt-6 rounded-lg border border-border-subtle bg-surface-1 p-5">
              <PermissionRow
                name="Microphone"
                blurb="Captures your voice"
                why="Captures your side of the call so practice mode and the coach can hear your questions and the report can review how you asked them. Audio is transcribed live and isn't stored as audio by Nugget."
                status={permsStatus?.mic ?? null}
                pending={permsRequesting}
              />
              <PermissionRow
                name="Screen Recording"
                blurb={<>Captures their voice. <strong className="font-bold text-text-primary">NEVER</strong> records your screen or takes screenshots</>}
                why="On macOS, the other person's audio only reaches apps through the Screen Recording permission. Nugget uses it solely to capture their voice for transcription — it never records your screen or takes screenshots."
                note="macOS only."
                status={permsStatus?.screen_recording ?? null}
                pending={permsRequesting}
              />
              <PermissionRow
                name="Notifications"
                blurb="Alerts you when calls start"
                why="Alerts you when a call is detected so you can start recording, and warns you before a call auto-stops — handy when you've switched to another window."
                status={permsStatus?.notifications ?? null}
                pending={permsRequesting}
              />
            </div>

            {permsError && (
              <p className="mt-3 text-xs text-signal-critical">
                Couldn&rsquo;t trigger prompts: {permsError}. You can grant
                later in System Settings.
              </p>
            )}

            <div className="mt-8 flex items-center gap-4">
              <Button variant="ghost" onClick={() => setStep("privacy")}>
                Back
              </Button>
              {!permsStatus ? (
                <Button
                  onClick={() => void handleGrantPermissions()}
                  disabled={permsRequesting}
                >
                  {permsRequesting ? "Requesting…" : "Grant permissions"}
                </Button>
              ) : (
                <Button onClick={() => setStep("disclosure")}>Continue</Button>
              )}
              {!permsStatus && (
                <button
                  type="button"
                  onClick={() => setStep("disclosure")}
                  className="text-xs text-text-faint underline-offset-2 transition-colors hover:text-text-muted hover:underline"
                >
                  Skip for now
                </button>
              )}
            </div>
          </Card>
        )}

        {step === "disclosure" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Get Consent Before Recording
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              Try something like:
            </p>
            <blockquote className="mt-8 border-l-2 border-accent pl-5 font-serif text-xl leading-snug text-text-primary">
              &ldquo;Before we get started — I&rsquo;d like to record this
              call so I can focus on the conversation. Are you okay with
              that?&rdquo;
            </blockquote>
            <p className="mt-6 text-sm leading-relaxed text-text-muted">
              If they agree, start the recording. If they say no, don&rsquo;t
              record. This is general guidance, not legal advice, and
              requirements vary by jurisdiction.
            </p>
            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("permissions")}>
                Back
              </Button>
              <Button onClick={finish}>Finish</Button>
            </div>
          </Card>
        )}
      </div>
    </div>
  );
}
