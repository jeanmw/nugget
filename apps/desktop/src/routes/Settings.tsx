import { useCallback, useEffect, useRef, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { getVersion } from "@tauri-apps/api/app";
import { emit } from "@tauri-apps/api/event";
import Button from "@/components/Button";
import Card from "@/components/Card";
import PageHeader from "@/components/PageHeader";
import Breadcrumb from "@/components/Breadcrumb";
import { PermissionsSection } from "@/components/Permissions";
import GoogleCalendarSection from "@/components/GoogleCalendarSection";
import {
  getSettings,
  updateSettings,
  setLaunchAtLogin,
  fetchFounderWebsiteContext,
  recordFounderWebsiteContextToggled,
} from "@/lib/ipc";

/** Ceiling for the founder-context blurb. Deliberately far below the
 *  100,000 a custom-mode description gets: that one is a compile-time
 *  input the backend distils into a rulebook, whereas this string is
 *  injected verbatim into the live system prompt (`compose_system_prompt`)
 *  for the coach, guidance, ask and audit surfaces. It prompt-caches
 *  cleanly (session-stable), so the cost is bounded — the reason to keep
 *  it tight is attention, not spend: a long brief competes with the
 *  coaching rules in a base prompt that is only ~2-4K tokens. */
const FOUNDER_CONTEXT_MAX = 4000;

/** Domain-length ceiling. This is an identifier, not prose — it never
 *  reaches a prompt, it just resolves to the founder's own domain. */
const FOUNDER_WEBSITE_MAX = 200;

/** Split the newline/comma-separated textarea into the string[] the Rust
 *  settings expect. Lowercased because counterpart matching is
 *  case-insensitive and a stored mixed-case alias would silently miss. */
function parseEmailList(raw: string): string[] {
  return raw
    .split(/[\n,]/)
    .map((e) => e.trim().toLowerCase())
    .filter((e) => e.length > 0)
    .slice(0, 20);
}

/** Bare host, lowercased, without scheme, www, path, or trailing slash, so
 *  "https://www.acme.com/about" and "acme.com" compare equal. */
function normalizeHost(value: string): string {
  return value
    .trim()
    .toLowerCase()
    .replace(/^https?:\/\//, "")
    .replace(/^www\./, "")
    .split("/")[0]!
    .replace(/\/$/, "");
}

/** Whole months between an ISO timestamp and now. Drives a passive
 *  re-fetch hint; a redesigned site still describes the same business, so
 *  age is a suggestion, not a warning. */
function monthsSince(iso: string): number {
  const then = new Date(iso).getTime();
  if (Number.isNaN(then)) return 0;
  return Math.floor((Date.now() - then) / (1000 * 60 * 60 * 24 * 30));
}

export default function Settings(): JSX.Element {
  const navigate = useNavigate();
  const [theme, setThemeState] = useState<"dark" | "light">(() => {
    return (localStorage.getItem("nugget-theme") as "dark" | "light") ?? "light";
  });

  function setTheme(t: "dark" | "light"): void {
    setThemeState(t);
    document.documentElement.setAttribute("data-theme", t);
    localStorage.setItem("nugget-theme", t);
    // Propagate to other windows (e.g. the compact overlay), which have
    // their own document and won't see this change otherwise.
    void emit("theme:changed", t);
  }
  const [nudgeStyle, setNudgeStyle] = useState<"emoji_and_text" | "emoji_only">("emoji_and_text");
  const [startAtLogin, setStartAtLogin] = useState(false);
  const [meetingDetectionEnabled, setMeetingDetectionEnabled] = useState(true);
  const [autoStopOnEnd, setAutoStopOnEnd] = useState(true);
  const [maxSessionHoursEnabled, setMaxSessionHoursEnabled] = useState(true);
  const [coachNotificationsEnabled, setCoachNotificationsEnabled] =
    useState(false);
  const [useCallContextForCoaching, setUseCallContextForCoaching] =
    useState(true);
  const [autoSelectCoach, setAutoSelectCoach] = useState(true);
  const [coachingWindowMode, setCoachingWindowMode] = useState<
    "full" | "compact"
  >("compact");
  const [founderContext, setFounderContext] = useState<string>("");
  const [founderName, setFounderName] = useState<string>("");
  const [founderWebsite, setFounderWebsite] = useState<string>("");
  const [websiteContext, setWebsiteContext] = useState("");
  const [websiteFetchedAt, setWebsiteFetchedAt] = useState<string | null>(null);
  const [websiteContextSource, setWebsiteContextSource] = useState<string | null>(null);
  const [includeWebsiteContext, setIncludeWebsiteContext] = useState(true);
  const [fetching, setFetching] = useState(false);
  const [websiteFetchError, setWebsiteFetchError] = useState<string | null>(null);
  // Newline-separated in the textarea, string[] on the wire.
  const [founderOtherEmails, setFounderOtherEmails] = useState<string>("");
  const [founderSaveState, setFounderSaveState] =
    useState<"idle" | "saving" | "saved" | "failed">("idle");
  const [installId, setInstallId] = useState<string | null>(null);
  const [installIdCopied, setInstallIdCopied] = useState(false);
  const [appVersion, setAppVersion] = useState<string | null>(null);
  const [settingsLoaded, setSettingsLoaded] = useState(false);
  // Last-saved value of includeWebsiteContext, so handleSaveFounder can tell
  // a genuine flip from a resave of an unchanged toggle. Starts matching the
  // state default and is corrected once settings load, in case a fresh
  // install saves before the load effect runs.
  const includeWebsiteContextBaseline = useRef(true);

  useEffect(() => {
    getVersion()
      .then(setAppVersion)
      .catch((e) => console.error("failed to read app version", e));
  }, []);

  async function handleCopyInstallId(): Promise<void> {
    if (!installId) return;
    try {
      await writeText(installId);
      setInstallIdCopied(true);
      window.setTimeout(() => setInstallIdCopied(false), 1500);
    } catch (e) {
      console.error("failed to copy install id", e);
    }
  }

  // Launch-at-login has an OS-level side effect (registering the login
  // item), so it goes through its own command on user action rather
  // than the generic settings-persist effect. Optimistic; reverts on
  // failure so the toggle never lies about the real OS state.
  async function handleStartAtLoginChange(next: boolean): Promise<void> {
    setStartAtLogin(next);
    try {
      await setLaunchAtLogin(next);
    } catch (e) {
      console.error("failed to set launch at login", e);
      setStartAtLogin(!next);
    }
  }

  useEffect(() => {
    getSettings()
      .then((raw) => {
        const md = (raw as {
          meeting_detection?: {
            enabled?: boolean;
            auto_stop_on_end?: boolean;
            max_session_hours?: number | null;
          };
        }).meeting_detection;
        if (md && typeof md.enabled === "boolean") {
          setMeetingDetectionEnabled(md.enabled);
        }
        if (md && typeof md.auto_stop_on_end === "boolean") {
          setAutoStopOnEnd(md.auto_stop_on_end);
        }
        if (md && (typeof md.max_session_hours === "number" || md.max_session_hours === null)) {
          setMaxSessionHoursEnabled(md.max_session_hours !== null);
        }
        const coach = (raw as {
          coach?: {
            coach_notifications?: boolean;
            use_call_context_for_coaching?: boolean;
            auto_select_coach?: boolean;
          };
        }).coach;
        if (coach && typeof coach.coach_notifications === "boolean") {
          setCoachNotificationsEnabled(coach.coach_notifications);
        }
        if (coach && typeof coach.use_call_context_for_coaching === "boolean") {
          setUseCallContextForCoaching(coach.use_call_context_for_coaching);
        }
        if (coach && typeof coach.auto_select_coach === "boolean") {
          setAutoSelectCoach(coach.auto_select_coach);
        }
        const ui = (raw as {
          ui?: { coaching_window_mode?: string; start_at_login?: boolean };
        }).ui;
        if (ui && (ui.coaching_window_mode === "full" || ui.coaching_window_mode === "compact")) {
          setCoachingWindowMode(ui.coaching_window_mode);
        }
        if (ui && typeof ui.start_at_login === "boolean") {
          setStartAtLogin(ui.start_at_login);
        }
        const founder = (raw as {
          founder?: {
            what_youre_working_on?: string | null;
            founder_name?: string | null;
            website?: string | null;
            other_emails?: string[] | null;
            website_context?: string | null;
            website_context_fetched_at?: string | null;
            website_context_source?: string | null;
            include_website_context?: boolean;
          };
        }).founder;
        if (founder && typeof founder.what_youre_working_on === "string") {
          setFounderContext(founder.what_youre_working_on);
        }
        if (founder && typeof founder.founder_name === "string") {
          setFounderName(founder.founder_name);
        }
        if (founder && typeof founder.website === "string") {
          setFounderWebsite(founder.website);
        }
        if (founder && Array.isArray(founder.other_emails)) {
          setFounderOtherEmails(founder.other_emails.join("\n"));
        }
        if (founder && typeof founder.website_context === "string") {
          setWebsiteContext(founder.website_context);
        }
        if (founder && typeof founder.website_context_fetched_at === "string") {
          setWebsiteFetchedAt(founder.website_context_fetched_at);
        }
        if (founder && typeof founder.website_context_source === "string") {
          setWebsiteContextSource(founder.website_context_source);
        }
        if (founder && typeof founder.include_website_context === "boolean") {
          setIncludeWebsiteContext(founder.include_website_context);
          includeWebsiteContextBaseline.current = founder.include_website_context;
        }
        // install_id lives under settings.privacy; surface it here so
        // beta testers (and admins onboarding them) can copy it without
        // hunting through settings.json on disk.
        const privacy = (raw as {
          privacy?: { install_id?: string | null };
        }).privacy;
        if (privacy && typeof privacy.install_id === "string") {
          setInstallId(privacy.install_id);
        }
      })
      .catch(console.error)
      .finally(() => {
        setSettingsLoaded(true);
      });
  }, []);

  // Persist non-text toggles after initial hydration. Interviewer
  // text + name are debounced separately below so keystrokes don't
  // fire one IPC per letter.
  useEffect(() => {
    if (!settingsLoaded) return;
    updateSettings({
      meeting_detection: {
        enabled: meetingDetectionEnabled,
        auto_stop_on_end: autoStopOnEnd,
        max_session_hours: maxSessionHoursEnabled ? 4 : null,
      },
      coach: {
        coach_notifications: coachNotificationsEnabled,
        use_call_context_for_coaching: useCallContextForCoaching,
        auto_select_coach: autoSelectCoach,
      },
      ui: {
        coaching_window_mode: coachingWindowMode,
      },
    }).catch((e) => console.error("failed to save settings", e));
  }, [
    settingsLoaded,
    meetingDetectionEnabled,
    autoStopOnEnd,
    maxSessionHoursEnabled,
    coachNotificationsEnabled,
    useCallContextForCoaching,
    autoSelectCoach,
    coachingWindowMode,
  ]);

  useEffect(() => {
    if (!settingsLoaded) return;
    const h = window.setTimeout(() => {
      updateSettings({
        founder: { what_youre_working_on: founderContext.trim() || null },
      }).catch((e) => console.error("failed to save founder context", e));
    }, 400);
    return () => window.clearTimeout(h);
  }, [settingsLoaded, founderContext]);

  useEffect(() => {
    if (!settingsLoaded) return;
    const h = window.setTimeout(() => {
      updateSettings({
        founder: { founder_name: founderName.trim() || null },
      }).catch((e) => console.error("failed to save founder name", e));
    }, 400);
    return () => window.clearTimeout(h);
  }, [settingsLoaded, founderName]);

  useEffect(() => {
    if (!settingsLoaded) return;
    const h = window.setTimeout(() => {
      updateSettings({
        founder: { website: founderWebsite.trim() || null },
      }).catch((e) => console.error("failed to save founder website", e));
    }, 400);
    return () => window.clearTimeout(h);
  }, [settingsLoaded, founderWebsite]);

  useEffect(() => {
    if (!settingsLoaded) return;
    const h = window.setTimeout(() => {
      updateSettings({ founder: { other_emails: parseEmailList(founderOtherEmails) } }).catch(
        (e) => console.error("failed to save founder other emails", e),
      );
    }, 400);
    return () => window.clearTimeout(h);
  }, [settingsLoaded, founderOtherEmails]);

  // Explicit save: writes all three fields at once, so it lands even if the
  // user hits it inside the debounce window. Deliberately not gated on a
  // dirty check — pressing Save on unchanged fields should still confirm.
  const handleSaveFounder = useCallback(async (): Promise<void> => {
    setFounderSaveState("saving");
    try {
      await updateSettings({
        founder: {
          what_youre_working_on: founderContext.trim() || null,
          founder_name: founderName.trim() || null,
          website: founderWebsite.trim() || null,
          other_emails: parseEmailList(founderOtherEmails),
          website_context: websiteContext.trim() || null,
          website_context_fetched_at: websiteFetchedAt,
          website_context_source: websiteContextSource,
          include_website_context: includeWebsiteContext,
        },
      });
      setFounderSaveState("saved");
      window.setTimeout(() => setFounderSaveState("idle"), 1800);
      // Best-effort telemetry, and only for an actual flip: a Save on an
      // unchanged toggle shouldn't read as the founder having toggled it.
      if (includeWebsiteContext !== includeWebsiteContextBaseline.current) {
        includeWebsiteContextBaseline.current = includeWebsiteContext;
        void recordFounderWebsiteContextToggled(includeWebsiteContext).catch(() => {});
      }
    } catch (e) {
      console.error("failed to save founder settings", e);
      setFounderSaveState("failed");
      window.setTimeout(() => setFounderSaveState("idle"), 2600);
    }
  }, [
    founderContext,
    founderName,
    founderWebsite,
    founderOtherEmails,
    websiteContext,
    websiteFetchedAt,
    websiteContextSource,
    includeWebsiteContext,
  ]);

  async function handleFetchWebsite(): Promise<void> {
    setFetching(true);
    setWebsiteFetchError(null);
    try {
      const text = await fetchFounderWebsiteContext(founderWebsite);
      setWebsiteContext(text);
      setWebsiteFetchedAt(new Date().toISOString());
      // Recorded so a later change to the website field is detectable.
      setWebsiteContextSource(founderWebsite.trim());
    } catch {
      // A JS-shell or cookie-walled page is the common failure. Say so
      // rather than leaving an empty box that looks like a silent success.
      setWebsiteFetchError(
        "Could not read that page. Some sites block automated readers, so write the box below in your own words instead.",
      );
    } finally {
      setFetching(false);
    }
  }

  return (
    <>
      <PageHeader
        title="Settings"
        leading={<Breadcrumb items={[{ label: "Home", to: "/" }, { label: "Settings" }]} />}
      />
      <div className="bg-surface-0 px-10 py-8">
        <div className="mx-auto max-w-3xl">
        <section className="mt-2">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Transcription
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            Transcription and coaching models are both managed by the Nugget
            team. No API keys are needed on this device.
          </p>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Permissions
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            Microphone captures your side; Screen Recording captures the other
            person (macOS). After granting in System Settings, fully quit and
            relaunch Nugget for the change to take effect.
          </p>
          <PermissionsSection />
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Meeting detection
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            When you open Zoom, Microsoft Teams, or a Google Meet tab,
            Nugget can offer to start a session in one click.
            Detection is purely local — only running processes and
            visible window titles are checked, nothing leaves your
            device. A session never starts without your explicit click.
          </p>
          <Card className="mt-3">
            <div className="flex items-center justify-between px-6 py-4">
              <div>
                <div className="text-sm text-text-primary">
                  Prompt when a meeting app is running
                </div>
                <div className="text-xs text-text-faint">
                  Zoom, Microsoft Teams, and Google Meet.
                </div>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={meetingDetectionEnabled ? "primary" : "ghost"}
                  onClick={() => setMeetingDetectionEnabled(true)}
                >
                  On
                </Button>
                <Button
                  size="sm"
                  variant={!meetingDetectionEnabled ? "primary" : "ghost"}
                  onClick={() => setMeetingDetectionEnabled(false)}
                >
                  Off
                </Button>
              </div>
            </div>
          </Card>
        </section>

        <GoogleCalendarSection />

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Recording
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            Nugget can stop a session for you when it looks like the call
            has ended. Both checks show a 60-second countdown banner with
            a &ldquo;Keep recording&rdquo; cancel — never a hard stop.
          </p>
          <Card className="mt-3">
            <div className="flex items-center justify-between border-b border-border-subtle px-6 py-4">
              <div>
                <div className="text-sm text-text-primary">
                  Auto-stop when the meeting window closes
                </div>
                <div className="text-xs text-text-faint">
                  Triggers ~60s after the detected meeting app
                  disappears, and only if no transcript activity in the
                  last 30s.
                </div>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={autoStopOnEnd ? "primary" : "ghost"}
                  onClick={() => setAutoStopOnEnd(true)}
                >
                  On
                </Button>
                <Button
                  size="sm"
                  variant={!autoStopOnEnd ? "primary" : "ghost"}
                  onClick={() => setAutoStopOnEnd(false)}
                >
                  Off
                </Button>
              </div>
            </div>
            <div className="flex items-center justify-between px-6 py-4">
              <div>
                <div className="text-sm text-text-primary">
                  Auto-stop after 4 hours
                </div>
                <div className="text-xs text-text-faint">
                  Safety net for sessions that run unattended. Independent
                  of the meeting-window check above.
                </div>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={maxSessionHoursEnabled ? "primary" : "ghost"}
                  onClick={() => setMaxSessionHoursEnabled(true)}
                >
                  On
                </Button>
                <Button
                  size="sm"
                  variant={!maxSessionHoursEnabled ? "primary" : "ghost"}
                  onClick={() => setMaxSessionHoursEnabled(false)}
                >
                  Off
                </Button>
              </div>
            </div>
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Startup
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            Keep pre-meeting reminders working even after you restart your
            computer. Nugget starts with your login, hidden in the menu bar
            / tray — it never opens a window or starts recording on its own.
          </p>
          <Card className="mt-3">
            <div className="flex items-center justify-between px-6 py-4">
              <div>
                <div className="text-sm text-text-primary">
                  Start Nugget at login
                </div>
                <div className="text-xs text-text-faint">
                  Runs quietly in the background so calendar and meeting
                  reminders fire after a reboot. Off by default.
                </div>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={startAtLogin ? "primary" : "ghost"}
                  onClick={() => handleStartAtLoginChange(true)}
                >
                  On
                </Button>
                <Button
                  size="sm"
                  variant={!startAtLogin ? "primary" : "ghost"}
                  onClick={() => handleStartAtLoginChange(false)}
                >
                  Off
                </Button>
              </div>
            </div>
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Coaching window
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            How coaching appears during a call. Full keeps the normal window
            with the transcript and ask. Compact tucks it away and floats a
            tiny always-on-top window with just the nudges; tap Ask on it to
            bring the full window back, and it expands to the summary when the
            call ends.
          </p>
          <Card className="mt-3">
            <div className="flex items-center justify-between px-6 py-4">
              <div>
                <div className="text-sm text-text-primary">
                  Window during a call
                </div>
                <div className="text-xs text-text-faint">
                  {coachingWindowMode === "compact"
                    ? "Tiny floating nudges-only overlay."
                    : "Normal window with transcript + ask."}
                </div>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={coachingWindowMode === "full" ? "primary" : "ghost"}
                  onClick={() => setCoachingWindowMode("full")}
                >
                  Full
                </Button>
                <Button
                  size="sm"
                  variant={
                    coachingWindowMode === "compact" ? "primary" : "ghost"
                  }
                  onClick={() => setCoachingWindowMode("compact")}
                >
                  Compact
                </Button>
              </div>
            </div>
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Coach notifications
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            Every coach nudge and guidance card also fires a native OS
            notification. Useful when Nugget is behind the video-call
            window. Independent of Meeting detection above.
          </p>
          <Card className="mt-3">
            <div className="flex items-center justify-between px-6 py-4">
              <div>
                <div className="text-sm text-text-primary">
                  Notify me when a nudge or question fires
                </div>
                <div className="text-xs text-text-faint">
                  In addition to the in-app pill and gutter card.
                </div>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={coachNotificationsEnabled ? "primary" : "ghost"}
                  onClick={() => setCoachNotificationsEnabled(true)}
                >
                  On
                </Button>
                <Button
                  size="sm"
                  variant={!coachNotificationsEnabled ? "primary" : "ghost"}
                  onClick={() => setCoachNotificationsEnabled(false)}
                >
                  Off
                </Button>
              </div>
            </div>
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Call context coaching
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            When you attach prospect notes, files, or URLs to a planned session,
            Nugget summarizes them once at session start and feeds the summary
            to the live coach and guidance loops. Turn this off to A/B test
            coaching quality without context — the summary is still generated
            and stored, it just won't be injected into prompts.
          </p>
          <Card className="mt-3">
            <div className="flex items-center justify-between px-6 py-4">
              <div>
                <div className="text-sm text-text-primary">
                  Use call context for live coaching
                </div>
                <div className="text-xs text-text-faint">
                  Injects the pre-call summary into each nudge and guidance tick.
                </div>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={useCallContextForCoaching ? "primary" : "ghost"}
                  onClick={() => setUseCallContextForCoaching(true)}
                >
                  On
                </Button>
                <Button
                  size="sm"
                  variant={!useCallContextForCoaching ? "primary" : "ghost"}
                  onClick={() => setUseCallContextForCoaching(false)}
                >
                  Off
                </Button>
              </div>
            </div>
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Auto-select coach (experimental)
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            In Auto-detect mode, Nugget watches the conversation and — once the
            call type is clear — quietly switches to the matching coach
            (built-in, one of your custom modes, or one built on the fly).
            No prompts mid-call; the mode chip just updates.
          </p>
          <Card className="mt-3">
            <div className="flex items-center justify-between px-6 py-4">
              <div>
                <div className="text-sm text-text-primary">
                  Detect the call type and switch coaches automatically
                </div>
                <div className="text-xs text-text-faint">
                  Applies to sessions started in Auto-detect mode only.
                </div>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={autoSelectCoach ? "primary" : "ghost"}
                  onClick={() => setAutoSelectCoach(true)}
                >
                  On
                </Button>
                <Button
                  size="sm"
                  variant={!autoSelectCoach ? "primary" : "ghost"}
                  onClick={() => setAutoSelectCoach(false)}
                >
                  Off
                </Button>
              </div>
            </div>
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Interviewer context
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            A brief on what you're building — the idea, who it's for, and
            what you're currently trying to learn. Travels with every
            session. Helps the coach tailor its flags and suggested
            follow-ups to your domain instead of generic advice.
          </p>
          <Card className="mt-3 divide-y divide-border-subtle">
            <div className="px-6 py-4">
              <label className="text-xs text-text-faint">Your first name</label>
              <p className="mt-0.5 text-[11px] text-text-faint">
                Used in email sign-offs. Leave blank and the draft will end with "Thanks," — no invented name.
              </p>
              <input
                type="text"
                value={founderName}
                onChange={(e) => setFounderName(e.target.value)}
                placeholder="e.g. Peter the Prospector"
                maxLength={60}
                className="mt-2 w-full rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
              />
            </div>
            <div className="px-6 py-4">
              <label className="text-xs text-text-faint">What you're working on</label>
              <textarea
                value={founderContext}
                onChange={(e) => setFounderContext(e.target.value)}
                placeholder="e.g. Prospecting AI tooling for sales teams"
                rows={6}
                maxLength={FOUNDER_CONTEXT_MAX}
                className="mt-2 w-full resize-y rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
              />
              <p className="mt-1.5 text-[11px] text-text-faint">
                Your product, your users, your domain expertise, and what you're hoping to learn right now. The more concrete this is, the better the coach calibrates question depth and recognises your jargon during live coaching. Not used in email drafts.
              </p>
              <div className="mt-1 text-right text-[10px] text-text-faint">
                {founderContext.length.toLocaleString()}/
                {FOUNDER_CONTEXT_MAX.toLocaleString()}
              </div>
            </div>
            <div className="px-6 py-4">
              <label className="text-xs text-text-faint">
                Your company or product website
              </label>
              <div className="mt-2 flex gap-2">
                <input
                  type="text"
                  value={founderWebsite}
                  onChange={(e) => setFounderWebsite(e.target.value)}
                  placeholder="e.g. yourcompany.com"
                  maxLength={FOUNDER_WEBSITE_MAX}
                  className="w-full rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                />
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={fetching || !founderWebsite.trim()}
                  onClick={() => void handleFetchWebsite()}
                >
                  {fetching ? "Fetching…" : "Fetch"}
                </Button>
              </div>
              <p className="mt-1.5 text-[11px] text-text-faint">
                Identifies your own domain, so calls with your teammates are
                never mistaken for calls with a customer. Fetch pulls a short
                brief off the page for you to edit below, and nothing reaches
                the coach until you save it. Links you attach to a specific
                call work differently: those fetch automatically and reach
                the coach unedited, with no review step like this one.
              </p>
              {websiteFetchError && (
                <div className="mt-2 rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-xs text-red-300">
                  {websiteFetchError}
                </div>
              )}
              {/* A changed URL usually means a different business, so the stored text
                  is wrong rather than merely dated. Nothing else surfaces that: the
                  fetched-at date still reads as recent, just for a site that is no
                  longer in the box above. */}
              {websiteContext.trim() &&
                websiteContextSource &&
                normalizeHost(websiteContextSource) !== normalizeHost(founderWebsite) && (
                  <div className="mt-2 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs text-amber-300">
                    This was fetched from {websiteContextSource}, which no longer matches
                    your website above. Re-fetch to update it, or edit the text yourself.
                  </div>
                )}
              <label
                htmlFor="founder-website-context"
                className="mt-3 block text-xs text-text-faint"
              >
                From your site
                {websiteFetchedAt && (
                  <span className="ml-2 text-[10px]">
                    last fetched {websiteFetchedAt.split("T")[0]}
                    {monthsSince(websiteFetchedAt) >= 6 && ", worth re-fetching"}
                  </span>
                )}
              </label>
              <textarea
                id="founder-website-context"
                value={websiteContext}
                onChange={(e) => setWebsiteContext(e.target.value)}
                rows={5}
                maxLength={FOUNDER_CONTEXT_MAX}
                placeholder="Fetch above, then edit freely. This is yours to correct."
                className="mt-2 w-full resize-y rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
              />
              <label className="mt-2 flex items-center gap-2 text-[11px] text-text-faint">
                <input
                  type="checkbox"
                  checked={includeWebsiteContext}
                  onChange={(e) => setIncludeWebsiteContext(e.target.checked)}
                />
                <span>Include this in my calls</span>
              </label>
            </div>
            <div className="px-6 py-4">
              <label className="text-xs text-text-faint">
                Your other email addresses
              </label>
              <textarea
                value={founderOtherEmails}
                onChange={(e) => setFounderOtherEmails(e.target.value)}
                placeholder={"jean.personal@gmail.com\nj.doe@oldcompany.com"}
                rows={2}
                className="mt-2 w-full resize-y rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
              />
              <p className="mt-1.5 text-[11px] text-text-faint">
                One per line. Any address that lands on your invites but is
                still <em>you</em> &mdash; a personal account, an old work
                address. Without these, an invite that carries your second
                address can have that address picked as the person you're
                meeting, quietly linking your own calls to each other.
              </p>
            </div>
            {/* Name, working-on, the website URL, and other-emails autosave
                on a debounce (above); the four fields Fetch fills in (the
                brief, its fetched-at date, its source, and the include
                toggle) do not, so a fetched-and-edited brief is never saved
                half-written mid-edit. The button covers both: for the
                autosaving fields it flushes the pending debounce and
                confirms (a form with no Save reads as unsaved work no
                matter what it does); for the fetched fields it is the only
                way they save at all. */}
            <div className="flex items-center gap-3 px-6 py-4">
              <Button
                size="sm"
                variant="primary"
                disabled={founderSaveState === "saving"}
                onClick={() => void handleSaveFounder()}
              >
                {founderSaveState === "saving" ? "Saving…" : "Save"}
              </Button>
              <span
                aria-live="polite"
                className={`text-[11px] transition-opacity duration-200 ${
                  founderSaveState === "saved"
                    ? "text-signal-ok opacity-100"
                    : founderSaveState === "failed"
                      ? "text-signal-critical opacity-100"
                      : "opacity-0"
                }`}
              >
                {founderSaveState === "failed" ? "Couldn't save" : "Saved"}
              </span>
              <span className="ml-auto text-[11px] text-text-faint">
                Changes save automatically
              </span>
            </div>
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Custom modes <span className="ml-1 lowercase tracking-normal text-text-faint">(experimental)</span>
          </h2>
          <Card className="mt-3">
            <button
              type="button"
              onClick={() => navigate("/modes")}
              className="flex w-full items-center justify-between rounded-xl px-6 py-4 text-left transition-colors hover:bg-surface-2"
            >
              <div>
                <div className="text-sm text-text-primary">
                  Manage custom modes
                </div>
                <div className="text-xs text-text-faint">
                  Create, edit, and share modes tailored to the calls you take.
                </div>
              </div>
              <span aria-hidden="true" className="text-text-faint">
                &rarr;
              </span>
            </button>
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Appearance
          </h2>
          <Card className="mt-3 divide-y divide-border-subtle">
            <div className="flex items-center justify-between px-6 py-4">
              <div className="text-sm text-text-primary">Theme</div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={theme === "dark" ? "primary" : "ghost"}
                  onClick={() => setTheme("dark")}
                >
                  Dark
                </Button>
                <Button
                  size="sm"
                  variant={theme === "light" ? "primary" : "ghost"}
                  onClick={() => setTheme("light")}
                >
                  Light
                </Button>
              </div>
            </div>
            <div className="flex items-center justify-between px-6 py-4">
              <div>
                <div className="text-sm text-text-primary">Nudge style</div>
                <div className="text-xs text-text-faint">
                  {nudgeStyle === "emoji_and_text" ? "Emoji + short text" : "Emoji only (minimal)"}
                </div>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={nudgeStyle === "emoji_and_text" ? "primary" : "ghost"}
                  onClick={() => setNudgeStyle("emoji_and_text")}
                >
                  Text + Emoji
                </Button>
                <Button
                  size="sm"
                  variant={nudgeStyle === "emoji_only" ? "primary" : "ghost"}
                  onClick={() => setNudgeStyle("emoji_only")}
                >
                  Emoji only
                </Button>
              </div>
            </div>
          </Card>
        </section>

        {(installId || appVersion) && (
          <section className="mt-10">
            <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
              About
            </h2>
            <Card className="mt-3">
              {installId && (
                <div className="flex items-start justify-between gap-4 px-6 py-4">
                  <div className="min-w-0 flex-1">
                    <div className="text-sm text-text-primary">Install ID</div>
                    <div className="mt-1 break-all font-mono text-xs text-text-muted">
                      {installId}
                    </div>
                    <div className="mt-2 text-xs text-text-faint">
                      Send this ID to your Nugget admin to be granted beta access.
                    </div>
                  </div>
                  <Button
                    size="sm"
                    variant={installIdCopied ? "primary" : "ghost"}
                    onClick={() => void handleCopyInstallId()}
                  >
                    {installIdCopied ? "Copied" : "Copy"}
                  </Button>
                </div>
              )}
              {appVersion && (
                <div className="flex items-start justify-between gap-4 border-t border-border-subtle px-6 py-4">
                  <div className="min-w-0 flex-1">
                    <div className="text-sm text-text-primary">Version</div>
                    <div className="mt-1 font-mono text-xs text-text-muted">
                      {appVersion}
                    </div>
                  </div>
                </div>
              )}
            </Card>
          </section>
        )}

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Legal
          </h2>
          <Card className="mt-3">
            <Link
              to="/legal"
              className="flex items-center justify-between px-6 py-4 transition-colors hover:bg-surface-2 rounded-xl"
            >
              <div className="text-sm text-text-primary">
                Terms of Service &amp; Privacy Policy
              </div>
              <span className="text-text-faint">&rarr;</span>
            </Link>
          </Card>
        </section>
        </div>
      </div>
    </>
  );
}
