import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import Button from "@/components/Button";
import Card from "@/components/Card";
import {
  getApiKeyStatus,
  getSettings,
  saveApiKey,
  updateSettings,
} from "@/lib/ipc";
import type { AllApiKeyStatus, ApiKeyProvider, SingleKeyStatus } from "@/lib/types";

const KEY_PROVIDERS: { id: ApiKeyProvider; label: string; required: boolean; signUpUrl: string }[] = [
  { id: "deepgram", label: "Deepgram", required: true, signUpUrl: "https://deepgram.com/" },
  { id: "anthropic", label: "Anthropic", required: true, signUpUrl: "https://console.anthropic.com/" },
  { id: "openai", label: "OpenAI", required: false, signUpUrl: "https://platform.openai.com/" },
  { id: "google", label: "Google Gemini", required: false, signUpUrl: "https://aistudio.google.com/" },
  { id: "deepseek", label: "DeepSeek", required: false, signUpUrl: "https://platform.deepseek.com/" },
];

type ModelProvider = "anthropic" | "openai" | "google" | "deepseek";

const MODEL_OPTIONS: Record<ModelProvider, { id: string; label: string }[]> = {
  anthropic: [
    { id: "claude-haiku-4-5", label: "Claude Haiku 4.5" },
    { id: "claude-sonnet-4-6", label: "Claude Sonnet 4.6" },
    { id: "claude-opus-4-6", label: "Claude Opus 4.6" },
  ],
  openai: [
    { id: "gpt-5-mini", label: "GPT-5 mini" },
    { id: "gpt-5", label: "GPT-5" },
    { id: "o3", label: "o3" },
  ],
  google: [
    { id: "gemini-2.5-flash", label: "Gemini 2.5 Flash" },
    { id: "gemini-2.5-pro", label: "Gemini 2.5 Pro" },
  ],
  deepseek: [
    { id: "deepseek-v4", label: "DeepSeek-V4" },
  ],
};

/// Providers actually wired for the audit tier today. The Methodology
/// Audit row exposes a provider picker; live + guidance stay locked to
/// Anthropic for now (prompt caching + response-shape constraints —
/// see CLAUDE.md "Things that will burn you").
const AUDIT_PROVIDER_OPTIONS: { id: ModelProvider; label: string }[] = [
  { id: "anthropic", label: "Anthropic" },
  { id: "deepseek", label: "DeepSeek" },
];

interface LayerConfig {
  provider: ModelProvider;
  model: string;
}

function KeyRow({
  provider,
  status,
  onSaved,
}: {
  provider: (typeof KEY_PROVIDERS)[number];
  status: SingleKeyStatus;
  onSaved: () => void;
}): JSX.Element {
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function handleSave(): Promise<void> {
    setSaving(true);
    setError(null);
    try {
      await saveApiKey(provider.id, value);
      setValue("");
      setEditing(false);
      onSaved();
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(msg);
      console.error("[Settings] save_api_key failed:", msg);
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="px-6 py-4">
      <div className="flex items-center justify-between">
        <div>
          <div className="flex items-center gap-2">
            <span className="text-sm text-text-primary">{provider.label}</span>
            {provider.required && (
              <span className="rounded bg-accent/20 px-1.5 py-0.5 text-[10px] font-medium text-accent">
                Required
              </span>
            )}
          </div>
          <div className="mt-0.5 text-xs text-text-faint">
            {status.set ? (
              <span className="text-green-400">Set ({status.hint})</span>
            ) : (
              <span className="text-text-faint">Not set</span>
            )}
          </div>
        </div>
        {!editing && (
          <Button size="sm" variant="outline" onClick={() => setEditing(true)}>
            {status.set ? "Update" : "Set key"}
          </Button>
        )}
      </div>

      {editing && (
        <div className="mt-3 flex gap-2">
          <input
            type="password"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            placeholder={`Paste your ${provider.label} API key`}
            autoFocus
            className="h-9 flex-1 rounded-md border border-border-subtle bg-surface-2 px-3 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
            onKeyDown={(e) => {
              if (e.key === "Enter" && value.trim()) handleSave();
              if (e.key === "Escape") { setEditing(false); setValue(""); }
            }}
          />
          <Button
            size="sm"
            variant="primary"
            onClick={handleSave}
            disabled={!value.trim() || saving}
          >
            {saving ? "Saving..." : "Save"}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => { setEditing(false); setValue(""); }}
          >
            Cancel
          </Button>
        </div>
      )}

      {error && (
        <div className="mt-2 text-xs text-red-400">
          Error: {error}
        </div>
      )}

      {editing && (
        <div className="mt-2 text-xs text-text-faint">
          Get a key at{" "}
          <a
            href={provider.signUpUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="text-accent underline"
          >
            {provider.signUpUrl.replace("https://", "")}
          </a>
          . Stored in your OS keychain, never in a file.
        </div>
      )}
    </div>
  );
}

function Dropdown<T extends string>({
  value,
  options,
  onChange,
}: {
  value: T;
  options: { id: T; label: string }[];
  onChange: (v: T) => void;
}): JSX.Element {
  const [open, setOpen] = useState(false);
  const selected = options.find((o) => o.id === value);

  return (
    <div className="relative">
      <button
        type="button"
        onClick={() => setOpen(!open)}
        className="flex h-8 min-w-[140px] items-center justify-between gap-2 rounded-md border border-border-subtle bg-surface-2 px-3 text-xs text-text-primary transition-colors hover:border-text-faint focus:border-accent focus:outline-none"
      >
        <span>{selected?.label ?? value}</span>
        <span className="text-[10px] text-text-faint">{open ? "▲" : "▼"}</span>
      </button>
      {open && (
        <>
          <div
            className="fixed inset-0 z-20"
            onClick={() => setOpen(false)}
          />
          <div className="absolute left-0 top-full z-30 mt-1 min-w-[160px] overflow-hidden rounded-lg border border-border-subtle bg-surface-1 py-1 shadow-lg shadow-black/40">
            {options.map((opt) => (
              <button
                key={opt.id}
                type="button"
                onClick={() => {
                  onChange(opt.id);
                  setOpen(false);
                }}
                className={`flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs transition-colors hover:bg-surface-2 ${
                  opt.id === value
                    ? "text-accent"
                    : "text-text-primary"
                }`}
              >
                {opt.id === value && (
                  <span className="text-[10px]">✓</span>
                )}
                <span className={opt.id === value ? "" : "pl-4"}>
                  {opt.label}
                </span>
              </button>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

function ModelLayerRow({
  label,
  description,
  config,
  onChange,
  lockProvider = true,
  providerOptions,
}: {
  label: string;
  description: string;
  config: LayerConfig;
  onChange: (c: LayerConfig) => void;
  /** When true (the default), render only a model dropdown — live and
   *  guidance loops stay Anthropic-only today because they require
   *  prompt caching / specific response shapes. The audit row passes
   *  `lockProvider={false}` and an explicit `providerOptions` list. */
  lockProvider?: boolean;
  /** Provider choices to expose when `lockProvider` is false. Required
   *  in that case. Ignored when `lockProvider` is true. */
  providerOptions?: { id: ModelProvider; label: string }[];
}): JSX.Element {
  const models = MODEL_OPTIONS[config.provider];
  const resolvedProviderOptions =
    providerOptions ??
    (Object.keys(MODEL_OPTIONS) as ModelProvider[]).map((p) => ({
      id: p,
      label: p.charAt(0).toUpperCase() + p.slice(1),
    }));

  return (
    <div className="px-6 py-4">
      <div className="mb-3">
        <div className="text-sm text-text-primary">{label}</div>
        <div className="text-xs text-text-faint">{description}</div>
      </div>
      <div className="flex items-center gap-3">
        {!lockProvider && (
          <div className="flex flex-col gap-1">
            <label className="text-[10px] uppercase tracking-widest text-text-faint">
              Provider
            </label>
            <Dropdown
              value={config.provider}
              options={resolvedProviderOptions}
              onChange={(provider) => {
                const firstModel = MODEL_OPTIONS[provider]?.[0]?.id ?? "";
                onChange({ provider, model: firstModel });
              }}
            />
          </div>
        )}
        <div className="flex flex-col gap-1">
          <label className="text-[10px] uppercase tracking-widest text-text-faint">
            Model
          </label>
          <Dropdown
            value={config.model}
            options={models}
            onChange={(model) => onChange({ ...config, model })}
          />
        </div>
      </div>
    </div>
  );
}

export default function Settings(): JSX.Element {
  const navigate = useNavigate();
  const [keyStatus, setKeyStatus] = useState<AllApiKeyStatus | null>(null);
  const [theme, setThemeState] = useState<"dark" | "light">(() => {
    return (localStorage.getItem("discovery-theme") as "dark" | "light") ?? "dark";
  });

  function setTheme(t: "dark" | "light"): void {
    setThemeState(t);
    document.documentElement.setAttribute("data-theme", t);
    localStorage.setItem("discovery-theme", t);
  }
  const [nudgeStyle, setNudgeStyle] = useState<"emoji_and_text" | "emoji_only">("emoji_and_text");
  const [liveConfig, setLiveConfig] = useState<LayerConfig>({
    provider: "anthropic",
    model: "claude-haiku-4-5",
  });
  const [guidanceConfig, setGuidanceConfig] = useState<LayerConfig>({
    provider: "anthropic",
    model: "claude-sonnet-4-6",
  });
  const [auditConfig, setAuditConfig] = useState<LayerConfig>({
    provider: "anthropic",
    model: "claude-sonnet-4-6",
  });
  const [meetingDetectionEnabled, setMeetingDetectionEnabled] = useState(true);
  const [coachNotificationsEnabled, setCoachNotificationsEnabled] =
    useState(false);
  const [useCallContextForCoaching, setUseCallContextForCoaching] =
    useState(true);
  const [shareMetricsEnabled, setShareMetricsEnabled] = useState(true);
  const [founderContext, setFounderContext] = useState<string>("");
  const [founderName, setFounderName] = useState<string>("");
  const [settingsLoaded, setSettingsLoaded] = useState(false);

  function refreshKeys(): void {
    getApiKeyStatus().then(setKeyStatus).catch(console.error);
  }

  useEffect(() => {
    refreshKeys();
    // Hydrate model pickers from persisted settings.json. We avoid
    // saving back until after hydration completes, otherwise the initial
    // render would write the defaults over whatever the user had picked.
    getSettings()
      .then((raw) => {
        const models = (raw as { models?: Record<string, string> }).models;
        if (models) {
          if (models.live_provider && models.live_model) {
            setLiveConfig({
              provider: models.live_provider as ModelProvider,
              model: models.live_model,
            });
          }
          if (models.guidance_provider && models.guidance_model) {
            setGuidanceConfig({
              provider: models.guidance_provider as ModelProvider,
              model: models.guidance_model,
            });
          }
          if (models.audit_provider && models.audit_model) {
            setAuditConfig({
              provider: models.audit_provider as ModelProvider,
              model: models.audit_model,
            });
          }
        }
        const md = (raw as { meeting_detection?: { enabled?: boolean } })
          .meeting_detection;
        if (md && typeof md.enabled === "boolean") {
          setMeetingDetectionEnabled(md.enabled);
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
        const privacy = (raw as {
          privacy?: { share_anonymized_metrics?: boolean };
        }).privacy;
        if (privacy && typeof privacy.share_anonymized_metrics === "boolean") {
          setShareMetricsEnabled(privacy.share_anonymized_metrics);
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
      })
      .catch(console.error)
      .finally(() => {
        setSettingsLoaded(true);
      });
  }, []);

  // Persist settings changes after initial hydration. Model picks and
  // the meeting-detection toggle go through the same save endpoint.
  // settingsLoaded is in the dep array so this also fires once after
  // hydration, ensuring every field (including use_call_context_for_coaching)
  // is written explicitly to settings.json even if the user never toggles it.
  useEffect(() => {
    if (!settingsLoaded) return;
    updateSettings({
      models: {
        live_provider: liveConfig.provider,
        live_model: liveConfig.model,
        guidance_provider: guidanceConfig.provider,
        guidance_model: guidanceConfig.model,
        audit_provider: auditConfig.provider,
        audit_model: auditConfig.model,
      },
      meeting_detection: { enabled: meetingDetectionEnabled },
      coach: {
        coach_notifications: coachNotificationsEnabled,
        use_call_context_for_coaching: useCallContextForCoaching,
      },
      privacy: { share_anonymized_metrics: shareMetricsEnabled },
    }).catch((e) => console.error("failed to save settings", e));
  }, [
    settingsLoaded,
    liveConfig,
    guidanceConfig,
    auditConfig,
    meetingDetectionEnabled,
    coachNotificationsEnabled,
    useCallContextForCoaching,
    shareMetricsEnabled,
  ]);

  // Founder context + name save on a short debounce so keystrokes don't produce one IPC per letter.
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

  return (
    <div className="min-h-screen bg-surface-0 px-10 py-8">
      <div className="mx-auto max-w-3xl">
        <button
          onClick={() => navigate(-1)}
          className="mb-4 flex items-center gap-1 text-sm text-text-faint transition-colors hover:text-text-primary"
        >
          <span className="text-lg leading-none">&larr;</span> Back
        </button>

        <h1 className="font-serif text-4xl text-text-primary">Settings</h1>

        <section className="mt-8">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            API keys
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            Keys are stored in your OS keychain (macOS Keychain / Windows Credential Manager).
            They never leave your device except when making API calls from the Rust backend.
          </p>
          <Card className="mt-3 divide-y divide-border-subtle">
            {KEY_PROVIDERS.map((provider) => (
              <KeyRow
                key={provider.id}
                provider={provider}
                status={
                  keyStatus?.[provider.id] ?? { set: false, hint: null }
                }
                onSaved={refreshKeys}
              />
            ))}
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Models
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            Three layers, three different latency/quality tradeoffs. Live
            and guidance stay Anthropic-only because they require prompt
            caching to keep live-coaching cost sane. The post-call audit
            isn't on the hot path, so you can pick Anthropic or DeepSeek
            there. To ask ad-hoc questions with Gemini or OpenAI, use the
            guidance panel's provider picker.
          </p>
          <Card className="mt-3 divide-y divide-border-subtle">
            <ModelLayerRow
              label="Live nudges"
              description="Fires every ~12s during calls and needs to land before the next utterance. Favor speed — Haiku is the right default."
              config={liveConfig}
              onChange={setLiveConfig}
            />
            <ModelLayerRow
              label="Guidance cards"
              description="Slower side-panel pass every ~15s. Writes full follow-up questions, so favor reasoning over speed — Sonnet is the right default."
              config={guidanceConfig}
              onChange={setGuidanceConfig}
            />
            <ModelLayerRow
              label="Methodology Audit"
              description="Runs once after the call on the full transcript. Latency doesn't matter; quality does. Anthropic Sonnet/Opus or DeepSeek-V4."
              config={auditConfig}
              onChange={setAuditConfig}
              lockProvider={false}
              providerOptions={AUDIT_PROVIDER_OPTIONS}
            />
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Meeting detection
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            When you open Zoom, Microsoft Teams, or a Google Meet tab,
            Discovery can offer to start a session in one click.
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
            Coach notifications
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            Every coach nudge and guidance card also fires a native OS
            notification. Useful when Discovery is behind the video-call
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
            Discovery summarizes them once at session start and feeds the summary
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
            Privacy
          </h2>
          <p className="mt-1 text-xs text-text-faint">
            Anonymous usage metrics — counts, durations, and error
            codes — help us prioritise what to build. Transcripts,
            audit text, and nudge content are never sent.
          </p>
          <Card className="mt-3">
            <div className="flex items-center justify-between px-6 py-4">
              <div>
                <div className="text-sm text-text-primary">
                  Share anonymous usage metrics
                </div>
                <div className="text-xs text-text-faint">
                  No transcripts, no audit text, no API keys.
                </div>
              </div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={shareMetricsEnabled ? "primary" : "ghost"}
                  onClick={() => setShareMetricsEnabled(true)}
                >
                  On
                </Button>
                <Button
                  size="sm"
                  variant={!shareMetricsEnabled ? "primary" : "ghost"}
                  onClick={() => setShareMetricsEnabled(false)}
                >
                  Off
                </Button>
              </div>
            </div>
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Founder context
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
                placeholder="e.g. Aylon"
                maxLength={60}
                className="mt-2 w-full rounded-md border border-border-subtle bg-surface-0 px-3 py-2 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
              />
            </div>
            <div className="px-6 py-4">
              <label className="text-xs text-text-faint">What you're working on</label>
              <textarea
                value={founderContext}
                onChange={(e) => setFounderContext(e.target.value)}
                placeholder="e.g. Tool for SMB ops managers juggling payroll across 3 systems. Currently validating whether they actually keep a running spreadsheet workaround today."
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
      </div>
    </div>
  );
}
