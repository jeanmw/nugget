import { useState } from "react";
import { motion } from "framer-motion";
import { getCurrentWindow } from "@tauri-apps/api/window";
import Button from "@/components/Button";
import {
  CURRENT_TOS_VERSION,
  CURRENT_PP_VERSION,
  TOS_TEXT,
  PP_TEXT,
} from "@/lib/legal";
import { updateSettings } from "@/lib/ipc";

type Tab = "tos" | "pp";

interface TosAcceptanceGateProps {
  onAccepted: () => void;
}

export default function TosAcceptanceGate({
  onAccepted,
}: TosAcceptanceGateProps): JSX.Element {
  const [activeTab, setActiveTab] = useState<Tab>("tos");
  const [checked, setChecked] = useState(false);
  const [saving, setSaving] = useState(false);

  async function handleAccept(): Promise<void> {
    if (!checked || saving) return;
    setSaving(true);
    try {
      await updateSettings({
        legal: {
          tos_accepted_version: CURRENT_TOS_VERSION,
          pp_accepted_version: CURRENT_PP_VERSION,
          tos_accepted_at: new Date().toISOString(),
        },
      });
      onAccepted();
    } catch (e) {
      console.error("failed to save TOS acceptance", e);
      setSaving(false);
    }
  }

  async function handleDecline(): Promise<void> {
    try {
      await getCurrentWindow().close();
    } catch {
      window.close();
    }
  }

  const documentText = activeTab === "tos" ? TOS_TEXT : PP_TEXT;

  return (
    <div className="fixed inset-0 z-[100] flex flex-col bg-surface-0">
      <motion.div
        initial={{ opacity: 0, y: 12 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.25 }}
        className="flex flex-1 flex-col overflow-hidden"
      >
        {/* Header */}
        <div className="flex-shrink-0 px-10 pt-10 pb-4">
          <h1 className="font-serif text-3xl text-text-primary">
            Please review and accept our Terms of Service and Privacy Policy to
            continue.
          </h1>
        </div>

        {/* Tab switcher */}
        <div className="flex-shrink-0 px-10">
          <div className="flex gap-1 rounded-lg bg-surface-1 p-1 w-fit">
            <button
              type="button"
              onClick={() => setActiveTab("tos")}
              className={`rounded-md px-4 py-1.5 text-xs font-medium transition-colors ${
                activeTab === "tos"
                  ? "bg-surface-2 text-text-primary"
                  : "text-text-faint hover:text-text-muted"
              }`}
            >
              Terms of Service
            </button>
            <button
              type="button"
              onClick={() => setActiveTab("pp")}
              className={`rounded-md px-4 py-1.5 text-xs font-medium transition-colors ${
                activeTab === "pp"
                  ? "bg-surface-2 text-text-primary"
                  : "text-text-faint hover:text-text-muted"
              }`}
            >
              Privacy Policy
            </button>
          </div>
        </div>

        {/* Scrollable document */}
        <div className="flex-1 overflow-y-auto px-10 py-6">
          <div className="mx-auto max-w-3xl rounded-xl border border-border-subtle bg-surface-1 p-8">
            <pre className="whitespace-pre-wrap font-sans text-sm leading-relaxed text-text-muted">
              {documentText}
            </pre>
          </div>
        </div>

        {/* Fixed footer: checkbox + buttons */}
        <div className="flex-shrink-0 border-t border-border-subtle bg-surface-0 px-10 py-5">
          <div className="mx-auto flex max-w-3xl items-center justify-between">
            <label className="flex items-center gap-3 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={checked}
                onChange={(e) => setChecked(e.target.checked)}
                className="h-4 w-4 rounded border-border-strong bg-surface-1 text-accent accent-accent focus:ring-accent focus:ring-offset-0"
              />
              <span className="text-sm text-text-muted">
                I have read and agree to the Terms of Service and Privacy
                Policy.
              </span>
            </label>
            <div className="flex items-center gap-3">
              <Button
                variant="ghost"
                size="md"
                onClick={() => void handleDecline()}
              >
                Decline
              </Button>
              <Button
                variant="primary"
                size="md"
                disabled={!checked || saving}
                onClick={() => void handleAccept()}
              >
                {saving ? "Saving…" : "Accept"}
              </Button>
            </div>
          </div>
        </div>
      </motion.div>
    </div>
  );
}
