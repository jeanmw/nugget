import { useState } from "react";
import Button from "@/components/Button";
import Card from "@/components/Card";

type Step = "permissions" | "keys" | "disclosure";

const steps: { id: Step; label: string }[] = [
  { id: "permissions", label: "Permissions" },
  { id: "keys", label: "API keys" },
  { id: "disclosure", label: "Consent script" },
];

export default function Onboarding(): JSX.Element {
  const [step, setStep] = useState<Step>("permissions");
  const [deepgramKey, setDeepgramKey] = useState("");
  const [anthropicKey, setAnthropicKey] = useState("");

  const currentIndex = steps.findIndex((s) => s.id === step);

  return (
    <div className="min-h-screen bg-surface-0 px-10 py-16">
      <div className="mx-auto max-w-2xl">
        <div className="mb-12 flex items-center gap-4 text-xs uppercase tracking-[0.16em] text-text-faint">
          {steps.map((s, i) => (
            <div key={s.id} className="flex items-center gap-4">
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
              {i < steps.length - 1 ? (
                <span className="h-px w-6 bg-border-subtle" />
              ) : null}
            </div>
          ))}
        </div>

        {step === "permissions" ? (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Grant system permissions
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              Discovery needs microphone access and system audio capture to
              record both sides of your call. Nothing is uploaded anywhere you
              don&rsquo;t explicitly share.
            </p>
            <div className="mt-8 flex gap-3">
              <Button onClick={() => setStep("keys")}>Continue</Button>
            </div>
          </Card>
        ) : null}

        {step === "keys" ? (
          <Card className="p-8">
            <h2 className="font-serif text-3xl text-text-primary">
              Paste your API keys
            </h2>
            <p className="mt-4 text-sm leading-relaxed text-text-muted">
              Keys are stored in your OS keychain and never touch the backend.
            </p>
            <div className="mt-8 flex flex-col gap-4">
              <label className="flex flex-col gap-2">
                <span className="text-xs uppercase tracking-[0.12em] text-text-faint">
                  Deepgram
                </span>
                <input
                  type="password"
                  value={deepgramKey}
                  onChange={(e) => setDeepgramKey(e.target.value)}
                  placeholder="dg_..."
                  className="h-10 rounded-lg border border-border-subtle bg-surface-2 px-3 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                />
              </label>
              <label className="flex flex-col gap-2">
                <span className="text-xs uppercase tracking-[0.12em] text-text-faint">
                  Anthropic
                </span>
                <input
                  type="password"
                  value={anthropicKey}
                  onChange={(e) => setAnthropicKey(e.target.value)}
                  placeholder="sk-ant-..."
                  className="h-10 rounded-lg border border-border-subtle bg-surface-2 px-3 text-sm text-text-primary placeholder:text-text-faint focus:border-accent focus:outline-none"
                />
              </label>
            </div>
            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("permissions")}>
                Back
              </Button>
              <Button onClick={() => setStep("disclosure")}>Continue</Button>
            </div>
          </Card>
        ) : null}

        {step === "disclosure" ? (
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
            <div className="mt-8 flex gap-3">
              <Button variant="ghost" onClick={() => setStep("keys")}>
                Back
              </Button>
              <Button>Finish</Button>
            </div>
          </Card>
        ) : null}
      </div>
    </div>
  );
}
