import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import Button from "@/components/Button";
import Card from "@/components/Card";
import PageHeader from "@/components/PageHeader";
import Breadcrumb from "@/components/Breadcrumb";
import {
  compileCustomModePreview,
  deleteCustomMode,
  getSettings,
  listCustomModes,
  saveCustomMode,
  updateSettings,
} from "@/lib/ipc";
import type { CompiledMode, CustomMode } from "@/lib/types";

export default function Settings(): JSX.Element {
  const [theme, setThemeState] = useState<"dark" | "light">(() => {
    return (localStorage.getItem("nugget-theme") as "dark" | "light") ?? "dark";
  });

  function setTheme(t: "dark" | "light"): void {
    setThemeState(t);
    document.documentElement.setAttribute("data-theme", t);
    localStorage.setItem("nugget-theme", t);
  }
  const [nudgeStyle, setNudgeStyle] = useState<"emoji_and_text" | "emoji_only">("emoji_and_text");
  const [meetingDetectionEnabled, setMeetingDetectionEnabled] = useState(true);
  const [autoStopOnEnd, setAutoStopOnEnd] = useState(true);
  const [maxSessionHoursEnabled, setMaxSessionHoursEnabled] = useState(true);
  const [coachNotificationsEnabled, setCoachNotificationsEnabled] =
    useState(false);
  const [useCallContextForCoaching, setUseCallContextForCoaching] =
    useState(true);
  const [founderContext, setFounderContext] = useState<string>("");
  const [founderName, setFounderName] = useState<string>("");
  const [installId, setInstallId] = useState<string | null>(null);
  const [installIdCopied, setInstallIdCopied] = useState(false);
  const [settingsLoaded, setSettingsLoaded] = useState(false);

  const [customModes, setCustomModes] = useState<CustomMode[]>([]);
  const [customDescription, setCustomDescription] = useState("");
  const [compiling, setCompiling] = useState(false);
  const [compiledPreview, setCompiledPreview] = useState<CompiledMode | null>(null);
  const [saving, setSaving] = useState(false);
  const [customError, setCustomError] = useState<string | null>(null);

  async function refreshCustomModes(): Promise<void> {
    try {
      const list = await listCustomModes();
      setCustomModes(list);
    } catch (e) {
      console.error("failed to list custom modes", e);
    }
  }

  async function handleCompile(): Promise<void> {
    const trimmed = customDescription.trim();
    if (!trimmed) {
      setCustomError("Describe the mode first.");
      return;
    }
    setCustomError(null);
    setCompiling(true);
    setCompiledPreview(null);
    try {
      const result = await compileCustomModePreview(trimmed);
      setCompiledPreview(result);
    } catch (e) {
      setCustomError(`Compile failed: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setCompiling(false);
    }
  }

  async function handleSaveCompiled(): Promise<void> {
    if (!compiledPreview) return;
    setSaving(true);
    setCustomError(null);
    try {
      await saveCustomMode(compiledPreview, customDescription.trim());
      setCompiledPreview(null);
      setCustomDescription("");
      await refreshCustomModes();
    } catch (e) {
      setCustomError(`Save failed: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setSaving(false);
    }
  }

  async function handleDeleteCustomMode(id: string): Promise<void> {
    if (!window.confirm("Delete this custom mode? Sessions already started with it keep working.")) {
      return;
    }
    try {
      await deleteCustomMode(id);
      await refreshCustomModes();
    } catch (e) {
      setCustomError(`Delete failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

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
          coach?: { coach_notifications?: boolean; use_call_context_for_coaching?: boolean };
        }).coach;
        if (coach && typeof coach.coach_notifications === "boolean") {
          setCoachNotificationsEnabled(coach.coach_notifications);
        }
        if (coach && typeof coach.use_call_context_for_coaching === "boolean") {
          setUseCallContextForCoaching(coach.use_call_context_for_coaching);
        }
        const founder = (raw as {
          founder?: { what_youre_working_on?: string | null; founder_name?: string | null };
        }).founder;
        if (founder && typeof founder.what_youre_working_on === "string") {
          setFounderContext(founder.what_youre_working_on);
        }
        if (founder && typeof founder.founder_name === "string") {
          setFounderName(founder.founder_name);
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
      },
    }).catch((e) => console.error("failed to save settings", e));
  }, [
    settingsLoaded,
    meetingDetectionEnabled,
    autoStopOnEnd,
    maxSessionHoursEnabled,
    coachNotificationsEnabled,
    useCallContextForCoaching,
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
    refreshCustomModes();
  }, []);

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
            Interviewer context
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            A sentence or two about what you're working on — idea, audience,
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
                rows={4}
                maxLength={800}
                className="mt-2 w-full resize-y rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
              />
              <p className="mt-1.5 text-[11px] text-text-faint">
                Background about you and your domain expertise. Used to calibrate question depth and recognize jargon during live coaching. Not used in email drafts.
              </p>
              <div className="mt-1 text-right text-[10px] text-text-faint">
                {founderContext.length}/800
              </div>
            </div>
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Custom modes <span className="ml-1 lowercase tracking-normal text-text-faint">(experimental)</span>
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            Describe a kind of call you take and the moves you want to be held accountable for. Nugget compiles a coaching rulebook from your description. Saved modes show up in the picker on the home screen.
          </p>

          {customModes.length > 0 && (
            <Card className="mt-3 divide-y divide-border-subtle">
              {customModes.map((m) => (
                <div key={m.id} className="flex items-center justify-between px-6 py-3">
                  <div className="flex items-center gap-3">
                    <span
                      className="flex h-7 w-7 items-center justify-center rounded-md text-base"
                      style={{ backgroundColor: `${m.accent_color}22` }}
                    >
                      {m.emoji}
                    </span>
                    <div>
                      <div className="text-sm text-text-primary">{m.label}</div>
                      <div className="text-xs text-text-faint">{m.one_liner}</div>
                    </div>
                  </div>
                  <Button size="sm" variant="ghost" onClick={() => handleDeleteCustomMode(m.id)}>
                    Delete
                  </Button>
                </div>
              ))}
            </Card>
          )}

          <Card className="mt-3">
            <div className="px-6 py-4">
              <label className="text-xs text-text-faint">Describe the mode</label>
              <textarea
                value={customDescription}
                onChange={(e) => {
                  setCustomDescription(e.target.value);
                  if (customError) setCustomError(null);
                }}
                placeholder={`e.g. I'm a seed VC taking founder pitches. I want to catch when I'm getting wooed by hype instead of probing the business — fuzzy TAM math, traction claims without comparables, founder-market-fit handwaving, no clear ask.`}
                rows={6}
                maxLength={4000}
                disabled={compiling || saving}
                className="mt-2 w-full resize-y rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none disabled:opacity-60"
              />
              <div className="mt-1 text-right text-[10px] text-text-faint">
                {customDescription.length}/4000
              </div>
              <div className="mt-3 flex items-center justify-between gap-3">
                <span className="text-[11px] text-text-faint">
                  Compilation takes ~10s and runs through your backend proxy.
                </span>
                <Button
                  size="sm"
                  onClick={handleCompile}
                  disabled={compiling || saving || !customDescription.trim()}
                >
                  {compiling ? "Compiling…" : compiledPreview ? "Re-compile" : "Compile"}
                </Button>
              </div>
              {customError && (
                <div className="mt-3 rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-xs text-red-300">
                  {customError}
                </div>
              )}
            </div>
          </Card>

          {compiledPreview && (
            <Card className="mt-3">
              <div className="px-6 py-4">
                <div className="flex items-start justify-between gap-4">
                  <div className="flex items-center gap-3">
                    <span
                      className="flex h-9 w-9 items-center justify-center rounded-md text-xl"
                      style={{ backgroundColor: `${compiledPreview.accent_color}22` }}
                    >
                      {compiledPreview.emoji}
                    </span>
                    <div>
                      <div className="text-sm font-medium text-text-primary">{compiledPreview.label}</div>
                      <div className="text-xs text-text-faint">{compiledPreview.persona}</div>
                      <div className="mt-0.5 text-xs text-text-faint">{compiledPreview.one_liner}</div>
                    </div>
                  </div>
                  <div className="flex gap-2">
                    <Button size="sm" variant="ghost" onClick={() => setCompiledPreview(null)} disabled={saving}>
                      Discard
                    </Button>
                    <Button size="sm" onClick={handleSaveCompiled} disabled={saving}>
                      {saving ? "Saving…" : "Save"}
                    </Button>
                  </div>
                </div>

                <div className="mt-4 space-y-2">
                  {compiledPreview.coach_rules.map((rule) => (
                    <div
                      key={rule.id}
                      className="rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-xs"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-medium text-text-primary">
                          {rule.emoji_default} {rule.id} — {rule.name}
                        </span>
                        <span className="text-[10px] uppercase tracking-wider text-text-faint">
                          {rule.family}
                        </span>
                      </div>
                      <div className="mt-1 text-text-faint">{rule.trigger}</div>
                      <div className="mt-1 text-text-primary">→ {rule.nudge_action}</div>
                    </div>
                  ))}
                </div>

                {compiledPreview.shared_triggers.length > 0 && (
                  <div className="mt-3 flex flex-wrap items-center gap-1.5">
                    <span className="text-[10px] uppercase tracking-wider text-text-faint">
                      Shared triggers:
                    </span>
                    {compiledPreview.shared_triggers.map((t) => (
                      <span
                        key={t}
                        className="rounded-full border border-border-subtle px-2 py-0.5 text-[10px] text-text-faint"
                      >
                        {t}
                      </span>
                    ))}
                  </div>
                )}

                {compiledPreview.guidance_focus.length > 0 && (
                  <div className="mt-2 flex flex-wrap items-center gap-1.5">
                    <span className="text-[10px] uppercase tracking-wider text-text-faint">
                      Guidance focus:
                    </span>
                    {compiledPreview.guidance_focus.map((f) => (
                      <span
                        key={f}
                        className="rounded-full border border-border-subtle px-2 py-0.5 text-[10px] text-text-faint"
                      >
                        {f}
                      </span>
                    ))}
                  </div>
                )}
              </div>
            </Card>
          )}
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

        {installId && (
          <section className="mt-10">
            <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
              About
            </h2>
            <Card className="mt-3">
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
