import { useState } from "react";
import { useNavigate } from "react-router-dom";
import Button from "@/components/Button";
import Card from "@/components/Card";
import {
  requestOnboardingPermissions,
  type OnboardingPermissionStatus,
  type PermissionResult,
} from "@/lib/ipc";

type Step = "welcome" | "methodology" | "permissions" | "disclosure";

const STEPS: { id: Step; label: string }[] = [
  { id: "welcome", label: "Welcome" },
  { id: "methodology", label: "How it works" },
  { id: "permissions", label: "Permissions" },
  { id: "disclosure", label: "Consent script" },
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
  "https://nug-assets.nugget.rocks/nugget-intro-video.mp4";

/** Eight elements in MEDDPICC order with a one-liner each. Kept tight
 *  (≤6 words per gist) so the whole list reads as a glanceable column
 *  during onboarding rather than a wall of text. Audit + live coach do
 *  the real work of applying these. */
const MEDDPICC_ELEMENTS: { letter: string; name: string; gist: string }[] = [
  { letter: "M", name: "Metrics", gist: "quantified pain" },
  { letter: "E", name: "Economic Buyer", gist: "named person with budget" },
  { letter: "D", name: "Decision Criteria", gist: "what they look for" },
  { letter: "D", name: "Decision Process", gist: "how they evaluate" },
  { letter: "P", name: "Paper Process", gist: "procurement, legal, security" },
  { letter: "I", name: "Identify Pain", gist: "the actual problem" },
  { letter: "C", name: "Champion", gist: "your influential internal advocate" },
  { letter: "C", name: "Competition", gist: "alternatives, incl. status quo" },
];

/** One row in the permissions checklist. Status pill on the right
 *  reflects either the request-in-flight state (spinner) or the
 *  per-permission outcome returned by `requestOnboardingPermissions`. */
function PermissionRow({
  name,
  blurb,
  status,
  pending,
}: {
  name: string;
  blurb: string;
  status: PermissionResult | null;
  pending: boolean;
}): JSX.Element {
  return (
    <div className="flex items-start justify-between gap-4 py-2 first:pt-0 last:pb-0">
      <div className="min-w-0 flex-1">
        <div className="text-sm text-text-primary">{name}</div>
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
        <div className="mb-10 flex items-center gap-3 text-xs uppercase tracking-[0.16em] text-text-faint">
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
                Welcome to Nugget
              </h2>
              <p className="mt-4 text-sm leading-relaxed text-text-muted">
                Nugget listens to your customer calls and coaches you in real
                time — flagging weak moments and suggesting the question to
                ask next. After the call, you get a structured analysis you
                can learn from.
              </p>
              <div className="mt-8 flex items-center gap-4">
                <Button
                  onClick={() => setStep("methodology")}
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

        {step === "methodology" && (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              How it works
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              Two coaching modes — pick one per call.
            </p>

            <div className="mt-6 space-y-3">
              <div className="rounded-lg border border-border-subtle bg-surface-1 p-5">
                <div className="text-[10px] uppercase tracking-[0.16em] text-text-faint">
                  Discovery — default
                </div>
                <p className="mt-2 text-sm leading-relaxed text-text-muted">
                  For customer interviews. Nudges past-tense specifics over
                  hypotheticals, flags leading questions, and pushes you to
                  dig into pain instead of pitching.
                </p>
              </div>

              <div className="rounded-lg border border-border-subtle bg-surface-1 p-5">
                <div className="text-[10px] uppercase tracking-[0.16em] text-text-faint">
                  Sales
                </div>
                <p className="mt-2 text-sm leading-relaxed text-text-muted">
                  For first commercial calls. Tracks{" "}
                  <span className="font-medium text-text-primary">MEDDPICC</span>{" "}
                  — eight qualification dimensions used by both live nudges
                  and the post-call analysis:
                </p>
                <ul className="mt-3 space-y-1 text-xs leading-relaxed text-text-muted">
                  {MEDDPICC_ELEMENTS.map((el) => (
                    <li key={el.name} className="flex gap-3">
                      <span className="w-3 flex-shrink-0 font-mono font-semibold text-text-primary">
                        {el.letter}
                      </span>
                      <span>
                        <span className="font-medium text-text-primary">
                          {el.name}
                        </span>{" "}
                        — {el.gist}
                      </span>
                    </li>
                  ))}
                </ul>
              </div>
            </div>

            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("welcome")}>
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
                status={permsStatus?.mic ?? null}
                pending={permsRequesting}
              />
              <PermissionRow
                name="Screen Recording"
                blurb="Captures the other person's audio. macOS only."
                status={permsStatus?.screen_recording ?? null}
                pending={permsRequesting}
              />
              <PermissionRow
                name="Notifications"
                blurb="Lets Nugget alert you when calls start or end."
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
              <Button variant="ghost" onClick={() => setStep("methodology")}>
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
              If they say no, stop the recording. Nugget only works when both
              sides want an honest conversation.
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
