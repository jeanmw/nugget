import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import Button from "@/components/Button";
import Card from "@/components/Card";
import InfoTooltip from "@/components/InfoTooltip";
import Pill from "@/components/Pill";
import {
  requestOnboardingPermissions,
  type OnboardingPermissionStatus,
  type PermissionResult,
} from "@/lib/ipc";
import type { Nudge } from "@/lib/types";

type Step =
  | "welcome"
  | "live"
  | "ask"
  | "coaches"
  | "after"
  | "privacy"
  | "permissions"
  | "disclosure";

const STEPS: { id: Step; label: string }[] = [
  { id: "welcome", label: "Welcome" },
  { id: "live", label: "How it works" },
  { id: "ask", label: "Ask" },
  { id: "coaches", label: "Coaches" },
  { id: "after", label: "After the call" },
  { id: "privacy", label: "Privacy" },
  { id: "permissions", label: "Permissions" },
  { id: "disclosure", label: "Consent" },
];

/** localStorage flag — presence (any value) means the user has finished
 *  onboarding at least once and shouldn't be auto-routed back to it on
 *  the next launch. Cleared manually via DevTools for re-runs. */
export const ONBOARDING_FLAG_KEY = "nugget.onboardingSeen";

/** Intro video, served from the public Cloudflare R2 bucket
 *  (`nugget-assets`, custom domain `assets.nugget.rocks`). Hosted
 *  externally rather than bundled so the installer stays lean.
 *  Network-only on first launch; if R2 is unreachable, the video
 *  swaps to a graceful fallback and the user can still proceed.
 *  Note for devs: if the video fails to load on a machine where the
 *  domain just got connected, fully quit the app (not just close the
 *  window) — Tauri's webview caches DNS at process start, and a
 *  flush mid-session won't help. */
const INTRO_VIDEO_URL =
  "https://nug-assets.nugget.rocks/new-nugget-intro-video.mp4";

/** Canned nudges for the live-demo pill on the "How it works" step.
 *  These are throwaway fixtures — only `severity` + `headline` are read
 *  by <Pill>, but the full shape is built so the type stays honest. */
function demoNudge(
  id: string,
  severity: Nudge["severity"],
  kind: Nudge["kind"],
  headline: string,
  detail: string,
  suggestedFollowup: string,
): Nudge {
  return {
    id,
    sessionId: "onboarding-demo",
    kind,
    severity,
    headline,
    detail,
    quote: null,
    suggestedFollowup,
    tAnchor: 0,
    shownAt: null,
  };
}

/** null slots are the "listening" resting state — cycling through them
 *  reproduces the real glance-down rhythm: quiet, then a nudge, then
 *  quiet again. Headlines are kept short so the pill shows them in full,
 *  exactly as a real (well-written) nudge would. */
const DEMO_SEQUENCE: (Nudge | null)[] = [
  null,
  demoNudge(
    "d1",
    "warn",
    "leading_question",
    "Leading question",
    "You suggested the answer inside the question. Let them tell you unprompted.",
    "How do you handle that part today?",
  ),
  demoNudge(
    "d2",
    "critical",
    "missing_evidence",
    "Ask for a real example",
    "They are speaking in generalities. Anchor them to the last time it actually happened.",
    "When did this last bite you, and what did it cost?",
  ),
  null,
  demoNudge(
    "d3",
    "info",
    "good_specific",
    "Nice, a concrete example",
    "That is a specific past event, exactly what you want. Dig in while it is open.",
    "Walk me through what you did right after that.",
  ),
];

const demoSeverityColor: Record<Nudge["severity"], string> = {
  critical: "var(--color-signal-critical)",
  warn: "var(--color-signal-warn)",
  info: "var(--color-accent)",
};

/** Live, theme-accurate demo of the floating pill. Renders the SAME
 *  <Pill> the user sees mid-call (not a screenshot) with a ticking timer
 *  and a scripted nudge cycle, then expands the active nudge in full
 *  underneath — so onboarding trains them on the exact visual to glance
 *  at AND spells out what a nudge is telling them to do. */
function PillDemo(): JSX.Element {
  const [elapsed, setElapsed] = useState(132);
  const [phase, setPhase] = useState(0);
  useEffect(() => {
    const tick = setInterval(() => setElapsed((e) => e + 1), 1000);
    const cycle = setInterval(
      () => setPhase((p) => (p + 1) % DEMO_SEQUENCE.length),
      3200,
    );
    return () => {
      clearInterval(tick);
      clearInterval(cycle);
    };
  }, []);
  const nudge = DEMO_SEQUENCE[phase] ?? null;
  return (
    <div className="rounded-lg border border-border-subtle bg-gradient-to-b from-surface-1 to-surface-0 p-5">
      <div className="text-[10px] uppercase tracking-[0.16em] text-text-faint">
        Floats on top of your call
      </div>
      <div className="mt-4 flex justify-center">
        <Pill recording elapsedSec={elapsed} nudge={nudge} />
      </div>
      <div className="mt-4 min-h-[112px]">
        <AnimatePresence mode="wait">
          {nudge ? (
            <motion.div
              key={nudge.id}
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -8 }}
              transition={{ duration: 0.22 }}
              className="rounded-lg border border-border-subtle bg-surface-0 p-4"
              style={{
                borderLeft: `2px solid ${demoSeverityColor[nudge.severity]}`,
              }}
            >
              <div className="flex items-center gap-2">
                <span
                  className="h-1.5 w-1.5 shrink-0 rounded-full"
                  style={{ backgroundColor: demoSeverityColor[nudge.severity] }}
                />
                <span className="text-sm font-medium text-text-primary">
                  {nudge.headline}
                </span>
              </div>
              <p className="mt-1.5 text-xs leading-relaxed text-text-muted">
                {nudge.detail}
              </p>
              {nudge.suggestedFollowup ? (
                <p className="mt-2 text-xs leading-relaxed">
                  <span className="font-medium text-accent">Try asking: </span>
                  <span className="text-text-muted">
                    &ldquo;{nudge.suggestedFollowup}&rdquo;
                  </span>
                </p>
              ) : null}
            </motion.div>
          ) : (
            <motion.div
              key="listening"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={{ duration: 0.22 }}
              className="flex h-full items-center justify-center rounded-lg border border-dashed border-border-subtle p-4 text-xs text-text-faint"
            >
              Listening. Nudges appear here the moment something needs
              attention.
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </div>
  );
}

/** One coaching mode in the "Coaches" step. */
function CoachCard({
  tag,
  title,
  blurb,
}: {
  tag: string;
  title: string;
  blurb: string;
}): JSX.Element {
  return (
    <div className="rounded-lg border border-border-subtle bg-surface-1 p-5">
      <div className="text-[10px] uppercase tracking-[0.16em] text-text-faint">
        {tag}
      </div>
      <div className="mt-1 text-sm font-medium text-text-primary">{title}</div>
      <p className="mt-1.5 text-xs leading-relaxed text-text-muted">{blurb}</p>
    </div>
  );
}

/** One headline metric in the post-call report scaffold. */
function Stat({
  label,
  value,
  tone,
}: {
  label: string;
  value: string;
  tone?: "warn";
}): JSX.Element {
  return (
    <div>
      <div
        className={`font-serif text-2xl leading-none ${
          tone === "warn" ? "text-signal-warn" : "text-text-primary"
        }`}
      >
        {value}
      </div>
      <div className="mt-1 text-[10px] uppercase tracking-wide text-text-faint">
        {label}
      </div>
    </div>
  );
}

/** A win/miss highlight in the post-call report scaffold — pairs a real
 *  quote from the call with the coaching note attached to it, mirroring
 *  the AuditHighlight shape the live report renders. */
function HighlightCard({
  kind,
  speaker,
  quote,
  advice,
}: {
  kind: "win" | "miss";
  speaker: string;
  quote: string;
  advice: string;
}): JSX.Element {
  const tone =
    kind === "win"
      ? {
          color: "var(--color-signal-ok)",
          label: "Win",
          bg: "bg-signal-ok/[0.08]",
          border: "border-signal-ok/30",
        }
      : {
          color: "var(--color-signal-warn)",
          label: "Miss",
          bg: "bg-signal-warn/[0.08]",
          border: "border-signal-warn/30",
        };
  return (
    <div className={`rounded-lg border ${tone.border} ${tone.bg} p-4`}>
      <div className="flex items-center gap-2">
        <span
          className="text-[10px] font-semibold uppercase tracking-wide"
          style={{ color: tone.color }}
        >
          {tone.label}
        </span>
        <span className="text-[10px] uppercase tracking-wide text-text-faint">
          {speaker}
        </span>
      </div>
      <blockquote
        className="mt-2 border-l-2 pl-3 text-sm italic leading-snug text-text-primary"
        style={{ borderColor: tone.color }}
      >
        &ldquo;{quote}&rdquo;
      </blockquote>
      <p className="mt-2 text-xs leading-relaxed text-text-muted">{advice}</p>
    </div>
  );
}

/** Static mock of the ask surface — a question the user typed and
 *  Nugget's transcript-grounded answer. Illustrative copy only; the
 *  real surface is driven by `coach/ask.rs`. */
function AskDemo(): JSX.Element {
  return (
    <div className="rounded-lg border border-border-subtle bg-surface-1 p-5">
      <div className="flex justify-end">
        <div className="max-w-[80%] rounded-2xl rounded-br-sm bg-accent/15 px-4 py-2 text-sm text-text-primary">
          What did they say about their current workflow?
        </div>
      </div>
      <div className="mt-3 flex justify-start">
        <div className="max-w-[85%] rounded-2xl rounded-bl-sm bg-surface-2 px-4 py-3">
          <p className="text-sm leading-relaxed text-text-primary">
            They export to CSV about three times a month and reformat every
            column by hand. They called it &ldquo;the most annoying part of my
            week.&rdquo;
          </p>
          <p className="mt-2 text-[11px] text-text-faint">
            From the transcript · 12:04 and 18:37
          </p>
        </div>
      </div>
    </div>
  );
}

/** One row in the permissions checklist. Status pill on the right
 *  reflects either the request-in-flight state (spinner) or the
 *  per-permission outcome returned by `requestOnboardingPermissions`. */
function PermissionRow({
  name,
  blurb,
  why,
  status,
  pending,
}: {
  name: string;
  blurb: string;
  /** "Why do we need this" — surfaced via an info tooltip next to the name. */
  why: string;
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
  const [step, setStep] = useState<Step>("welcome");
  // Hide the <video> element if the asset fails to load (R2 down, DNS
  // not yet propagated for a new install, offline first launch). The
  // onboarding step still renders its headline + body — the video is
  // a nice-to-have, not a gate.
  const [videoFailed, setVideoFailed] = useState(false);
  // Continue is locked on the welcome step until the user finishes the
  // video. videoFailed flips the lock too so a broken asset doesn't trap
  // the user.
  const [videoEnded, setVideoEnded] = useState(false);
  // True once the video element has buffered enough to display its
  // first frame. The 72 MB intro takes a beat over slow connections;
  // we overlay a loading state on the black container until then so
  // users don't stare at a blank rectangle.
  const [videoReady, setVideoReady] = useState(false);
  const canAdvanceFromWelcome = videoEnded || videoFailed;

  // Permissions step state. `permsStatus` is null until the user clicks
  // "Grant permissions"; while the IPC is in-flight `permsRequesting`
  // is true. Continue on this step is enabled either after a successful
  // request OR if the user explicitly skips (handled inline).
  const [permsRequesting, setPermsRequesting] = useState(false);
  const [permsStatus, setPermsStatus] =
    useState<OnboardingPermissionStatus | null>(null);
  const [permsError, setPermsError] = useState<string | null>(null);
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

        {step === "welcome" && (
          <Card className="overflow-hidden p-0">
            {!videoFailed ? (
              <div className="relative aspect-video w-full bg-black">
                <video
                  src={INTRO_VIDEO_URL}
                  // No autoplay — without subtitles, the video needs
                  // sound, and unmuted autoplay is blocked by every
                  // webview engine. User clicks the standard play
                  // control once; audio plays from there.
                  controls
                  playsInline
                  preload="auto"
                  onLoadedData={() => setVideoReady(true)}
                  onEnded={() => setVideoEnded(true)}
                  onError={() => setVideoFailed(true)}
                  className="h-full w-full"
                />
                {!videoReady && (
                  // Overlay only — the <video> stays mounted underneath
                  // so onLoadedData / onError still fire. Pointer events
                  // pass through so the user could click play the moment
                  // the controls render.
                  <div className="pointer-events-none absolute inset-0 flex items-center justify-center bg-black/60">
                    <div className="flex items-center gap-3 text-xs text-text-faint">
                      <span className="inline-flex h-3 w-3 animate-spin rounded-full border-2 border-text-faint border-t-transparent" />
                      <span>Loading intro video…</span>
                    </div>
                  </div>
                )}
              </div>
            ) : (
              // Graceful fallback when the asset can't be reached.
              // The onboarding still works; the user just doesn't see
              // the intro clip.
              <div className="flex aspect-video w-full items-center justify-center bg-surface-1 px-6 text-center">
                <div className="text-xs text-text-faint">
                  Intro video unavailable. You can continue without it.
                </div>
              </div>
            )}
            <div className="p-8">
              <h2 className="font-serif text-3xl text-text-primary">
                Strike gold in every conversation.
              </h2>
              <p className="mt-4 text-sm leading-relaxed text-text-muted">
                Tell Nugget what a great call sounds like, what to listen for,
                and what to flag. It rides along live, nudges you in the
                moment, and writes up thorough coaching after. Build one for
                any call that matters. We&rsquo;re founders, so we made three
                to start: discovery, sales, and fundraising.
              </p>
              <div className="mt-8 flex items-center gap-4">
                <Button
                  onClick={() => setStep("live")}
                  disabled={!canAdvanceFromWelcome}
                  title={
                    canAdvanceFromWelcome
                      ? undefined
                      : "Finish the video to continue."
                  }
                >
                  Continue
                </Button>
              </div>
            </div>
          </Card>
        )}

        {step === "live" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Nugget coaches you live
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              This is a <span className="text-text-primary">live</span> coach,
              not just a note-taker. Keep Nugget open beside your meeting
              window during the call. A small pill floats on top and nudges
              you the moment something needs attention, so you can adjust
              while it still matters.
            </p>

            <div className="mt-6">
              <PillDemo />
            </div>

            <p className="mt-4 text-xs leading-relaxed text-text-faint">
              The pill is invisible to screen-share and recording, so the
              other side never sees it. Glance at it like a speedometer. Most
              of the call it just says &ldquo;listening.&rdquo;
            </p>

            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("welcome")}>
                Back
              </Button>
              <Button onClick={() => setStep("ask")}>Continue</Button>
            </div>
          </Card>
        )}

        {step === "ask" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Ask Nugget about the call
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              The nudges are not the only help. You can ask Nugget questions
              about the conversation at any point, whether you are still on the
              call or reviewing it days later. It answers from the transcript
              in seconds, so you never have to scrub back through a recording.
            </p>

            <div className="mt-6">
              <AskDemo />
            </div>

            <p className="mt-4 text-xs leading-relaxed text-text-faint">
              Useful mid-call when you blank on what they said earlier, and
              afterward when you are writing up notes or prepping a follow-up.
            </p>

            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("live")}>
                Back
              </Button>
              <Button onClick={() => setStep("coaches")}>Continue</Button>
            </div>
          </Card>
        )}

        {step === "coaches" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              A coach for every kind of call
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              Each coach knows what a great call of its kind sounds like and
              what to flag. Keep one for every type of call you run, then pick
              the right one each time you hit record. Start with one we built:
            </p>

            <div className="mt-6 grid grid-cols-1 gap-3 sm:grid-cols-3">
              <CoachCard
                tag="Discovery · default"
                title="Customer interviews"
                blurb="Pushes for past-tense specifics and real evidence; flags leading questions."
              />
              <CoachCard
                tag="Sales"
                title="First commercial calls"
                blurb="Tracks founder sales best practice across the MEDDPICC elements."
              />
              <CoachCard
                tag="Fundraising"
                title="Investor pitches"
                blurb="Listens for a crisp narrative, traction, and the questions investors ask."
              />
            </div>

            <div className="mt-4 rounded-lg border border-accent/40 bg-accent/[0.06] p-6">
              <div className="text-xs font-semibold uppercase tracking-[0.16em] text-accent">
                Or build your own
              </div>
              <p className="mt-2 text-sm leading-relaxed text-text-primary">
                Describe the goals you have for a certain kind of call, and
                Nugget compiles a live coach and a matching post-call report
                just for it.
              </p>
              <div className="mt-3 flex flex-wrap gap-2">
                {[
                  "User research",
                  "Partnership calls",
                  "Candidate screens",
                  "Board updates",
                ].map((example) => (
                  <span
                    key={example}
                    className="rounded-full border border-border-subtle bg-surface-2 px-2.5 py-1 text-xs text-text-muted"
                  >
                    {example}
                  </span>
                ))}
              </div>
            </div>

            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("ask")}>
                Back
              </Button>
              <Button onClick={() => setStep("after")}>Continue</Button>
            </div>
          </Card>
        )}

        {step === "after" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              A coaching report after every call
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              When the call ends, Nugget grades how it went against your
              coach: what you did well, what to fix, and the exact follow-ups
              to ask next time. That&rsquo;s how you improve call over call.
            </p>

            <div className="mt-6 rounded-lg border border-border-subtle bg-surface-1 p-6">
              <div className="flex items-baseline justify-between">
                <div className="text-[10px] uppercase tracking-[0.16em] text-text-faint">
                  Coaching report · Discovery
                </div>
                <div className="flex items-baseline gap-1.5">
                  <span className="font-serif text-3xl leading-none text-signal-ok">
                    7
                  </span>
                  <span className="text-xs text-text-faint">/ 10</span>
                </div>
              </div>

              <div className="mt-4 grid grid-cols-3 gap-3 border-t border-border-subtle pt-4">
                <Stat label="Your talk ratio" value="38%" />
                <Stat label="Specific answers" value="6" />
                <Stat label="Leading questions" value="2" tone="warn" />
              </div>

              <div className="mt-4 space-y-3">
                <HighlightCard
                  kind="win"
                  speaker="Prospect"
                  quote="Last month I exported to CSV three times and reformatted every column by hand."
                  advice="Strong. You anchored them to a specific, recent moment instead of a hypothetical."
                />
                <HighlightCard
                  kind="miss"
                  speaker="You"
                  quote="Would you pay for something that automated all this?"
                  advice="Leading and hypothetical. Ask what they have already tried and what it cost them instead."
                />
              </div>

              <div className="mt-4 border-t border-border-subtle pt-3">
                <div className="text-[10px] uppercase tracking-[0.16em] text-text-faint">
                  Ask next time
                </div>
                <ul className="mt-2 space-y-1.5">
                  <li className="flex gap-2 text-sm text-text-muted">
                    <span className="text-accent">→</span>
                    What did you try before this, and why did it not stick?
                  </li>
                  <li className="flex gap-2 text-sm text-text-muted">
                    <span className="text-accent">→</span>
                    Walk me through the last time this cost you real time.
                  </li>
                </ul>
              </div>
            </div>

            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("coaches")}>
                Back
              </Button>
              <Button onClick={() => setStep("privacy")}>Continue</Button>
            </div>
          </Card>
        )}

        {step === "privacy" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Your call data stays yours
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              Nugget is built so the substance of your calls lives with you,
              not with us.
            </p>

            <div className="mt-6 space-y-3">
              <div className="rounded-lg border border-border-subtle bg-surface-1 p-5">
                <div className="text-sm font-medium text-text-primary">
                  Stored only on your device
                </div>
                <p className="mt-1.5 text-xs leading-relaxed text-text-muted">
                  Transcripts, nudges, and coaching reports are saved locally
                  and encrypted at rest. They are never stored on our servers.
                </p>
              </div>
              <div className="rounded-lg border border-border-subtle bg-surface-1 p-5">
                <div className="text-sm font-medium text-text-primary">
                  Processed live, not retained
                </div>
                <p className="mt-1.5 text-xs leading-relaxed text-text-muted">
                  To transcribe and coach you in the moment, audio and
                  transcript snippets are sent securely to our transcription
                  and AI providers, used to generate your coaching, and not
                  kept by them or by us.
                </p>
              </div>
              <div className="rounded-lg border border-border-subtle bg-surface-1 p-5">
                <div className="text-sm font-medium text-text-primary">
                  Shared only when you choose
                </div>
                <p className="mt-1.5 text-xs leading-relaxed text-text-muted">
                  Nothing reaches a teammate unless you explicitly share it.
                  Only anonymous usage stats &mdash; never your call content
                  &mdash; come back to us, and you can opt out.
                </p>
              </div>
            </div>

            <p className="mt-4 text-xs leading-relaxed text-text-faint">
              Full details are in the Terms &amp; Privacy Policy you accepted
              on first launch.
            </p>

            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("after")}>
                Back
              </Button>
              <Button onClick={() => setStep("permissions")}>Continue</Button>
            </div>
          </Card>
        )}

        {step === "permissions" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Grant system permissions
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              Nugget needs microphone access and system audio capture to
              record both sides of your call, plus notifications so it can
              alert you when a meeting starts or stops. Nothing is uploaded
              anywhere you don&rsquo;t explicitly share.
            </p>

            <div className="mt-6 rounded-lg border border-border-subtle bg-surface-1 p-5">
              <PermissionRow
                name="Microphone"
                blurb="Your voice on the call."
                why="Captures your side of the call so the coach can hear your questions and the report can grade how you asked them. Audio is transcribed live and never kept after the session."
                status={permsStatus?.mic ?? null}
                pending={permsRequesting}
              />
              <PermissionRow
                name="Screen Recording"
                blurb="Captures the other person's audio. macOS only."
                why="On macOS, the other person's audio only reaches apps through the Screen Recording permission. Nugget uses it solely to capture their voice for transcription — it never records your screen or takes screenshots."
                status={permsStatus?.screen_recording ?? null}
                pending={permsRequesting}
              />
              <PermissionRow
                name="Notifications"
                blurb="Lets Nugget alert you when calls start or end."
                why="Alerts you when a call is detected so you can start recording, and warns you before a call auto-stops — handy when you've switched to another window."
                status={permsStatus?.notifications ?? null}
                pending={permsRequesting}
              />
            </div>

            {permsError && (
              <p className="mt-3 text-xs text-signal-error">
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
              {/* Escape hatch — if a prompt fails to surface or the
                  user already granted everything in System Settings,
                  let them move past this step without ceremony. */}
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
              Disclose before recording
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              Read this line at the top of every call. It keeps you on the
              right side of two-party consent laws and it sets a professional
              tone.
            </p>
            <blockquote className="mt-8 border-l-2 border-accent pl-5 font-serif text-xl leading-snug text-text-primary">
              &ldquo;Just so you know, I&rsquo;m recording this call so I can
              focus on the conversation instead of taking notes. Is that
              okay?&rdquo;
            </blockquote>
            <p className="mt-6 text-sm leading-relaxed text-text-muted">
              If they say no, stop recording. Nugget should only be used when
              both parties consent.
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
