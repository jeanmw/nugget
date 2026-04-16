import { useState } from "react";
import Button from "@/components/Button";
import Card from "@/components/Card";

type Layer = "live" | "audit";
type Provider = "anthropic" | "openai" | "google" | "groq";

const providerLabel: Record<Provider, string> = {
  anthropic: "Anthropic",
  openai: "OpenAI",
  google: "Google",
  groq: "Groq",
};

export default function Settings(): JSX.Element {
  const [theme, setTheme] = useState<"dark" | "light">("dark");
  const [nudgeStyle, setNudgeStyle] = useState<"gentle" | "direct">("direct");
  const [liveModel, setLiveModel] = useState<Provider>("anthropic");
  const [auditModel, setAuditModel] = useState<Provider>("anthropic");

  return (
    <div className="min-h-screen bg-surface-0 px-10 py-14">
      <div className="mx-auto max-w-3xl">
        <h1 className="font-serif text-4xl text-text-primary">Settings</h1>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            API keys
          </h2>
          <Card className="mt-3 divide-y divide-border-subtle">
            {(["Deepgram", "Anthropic", "OpenAI", "Google"] as const).map(
              (name) => (
                <div
                  key={name}
                  className="flex items-center justify-between px-6 py-4"
                >
                  <div>
                    <div className="text-sm text-text-primary">{name}</div>
                    <div className="text-xs text-text-faint">
                      Stored in OS keychain
                    </div>
                  </div>
                  <Button size="sm" variant="outline">
                    Update
                  </Button>
                </div>
              ),
            )}
          </Card>
        </section>

        <section className="mt-10">
          <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
            Models
          </h2>
          <Card className="mt-3 divide-y divide-border-subtle">
            {(
              [
                { id: "live" as Layer, label: "Live nudges" },
                { id: "audit" as Layer, label: "Methodology Audit" },
              ] as const
            ).map((row) => {
              const value = row.id === "live" ? liveModel : auditModel;
              const set = row.id === "live" ? setLiveModel : setAuditModel;
              return (
                <div
                  key={row.id}
                  className="flex items-center justify-between px-6 py-4"
                >
                  <div className="text-sm text-text-primary">{row.label}</div>
                  <select
                    value={value}
                    onChange={(e) => set(e.target.value as Provider)}
                    className="h-8 rounded-md border border-border-subtle bg-surface-2 px-3 text-xs text-text-primary focus:border-accent focus:outline-none"
                  >
                    {(Object.keys(providerLabel) as Provider[]).map((p) => (
                      <option key={p} value={p}>
                        {providerLabel[p]}
                      </option>
                    ))}
                  </select>
                </div>
              );
            })}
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
              <div className="text-sm text-text-primary">Nudge style</div>
              <div className="flex gap-2">
                <Button
                  size="sm"
                  variant={nudgeStyle === "gentle" ? "primary" : "ghost"}
                  onClick={() => setNudgeStyle("gentle")}
                >
                  Gentle
                </Button>
                <Button
                  size="sm"
                  variant={nudgeStyle === "direct" ? "primary" : "ghost"}
                  onClick={() => setNudgeStyle("direct")}
                >
                  Direct
                </Button>
              </div>
            </div>
          </Card>
        </section>
      </div>
    </div>
  );
}
