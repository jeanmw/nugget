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
    <div className="fixed inset-0 z-[100] flex items-center justify-center bg-surface-0">
      <motion.div
        initial={{ opacity: 0, scale: 0.97, y: 6 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        transition={{ type: "spring", stiffness: 380, damping: 32 }}
        className="flex w-[580px] max-h-[520px] flex-col rounded-xl border border-border-subtle bg-surface-1 shadow-2xl shadow-black/40"
      >
        {/* Header */}
        <div className="flex-shrink-0 px-6 pt-5 pb-3">
          <h2 className="text-base font-semibold text-text-primary">
            Welcome to Nugget
          </h2>
          <p className="mt-1 text-[12px] leading-normal text-text-faint">
            Your fast-track for finding PMF. Please review and accept our
            Terms of Service and Privacy Policy to continue.
          </p>
        </div>

        {/* Tab switcher */}
        <div className="flex-shrink-0 px-6">
          <div className="flex gap-px">
            <button
              type="button"
              onClick={() => setActiveTab("tos")}
              className={`rounded-t px-3 py-1.5 text-[11px] font-medium transition-colors ${
                activeTab === "tos"
                  ? "bg-surface-0 text-text-primary"
                  : "text-text-faint hover:text-text-muted"
              }`}
            >
              Terms of Service
            </button>
            <button
              type="button"
              onClick={() => setActiveTab("pp")}
              className={`rounded-t px-3 py-1.5 text-[11px] font-medium transition-colors ${
                activeTab === "pp"
                  ? "bg-surface-0 text-text-primary"
                  : "text-text-faint hover:text-text-muted"
              }`}
            >
              Privacy Policy
            </button>
          </div>
        </div>

        {/* Scrollable document area — inset container */}
        <div className="mx-6 flex-1 overflow-y-auto rounded border border-border-subtle bg-surface-0 p-4">
          <pre className="whitespace-pre-wrap text-[13px] leading-[1.55] text-text-muted" style={{ fontFamily: "var(--font-sans)" }}>
            {documentText}
          </pre>
        </div>

        {/* Footer: checkbox + buttons */}
        <div className="flex-shrink-0 border-t border-border-subtle px-6 py-4">
          <label className="flex items-start gap-2.5 cursor-pointer select-none">
            <input
              type="checkbox"
              checked={checked}
              onChange={(e) => setChecked(e.target.checked)}
              className="mt-0.5 h-3.5 w-3.5 flex-shrink-0 rounded-sm border-border-strong bg-surface-0 text-accent accent-accent focus:ring-accent focus:ring-offset-0"
            />
            <span className="text-[13px] leading-normal text-text-muted">
              I have read and agree to the Terms of Service and Privacy Policy.
            </span>
          </label>
          <div className="mt-3 flex items-center justify-end gap-3">
            <Button
              variant="ghost"
              size="sm"
              onClick={() => void handleDecline()}
            >
              Decline
            </Button>
            <Button
              variant="primary"
              size="sm"
              disabled={!checked || saving}
              onClick={() => void handleAccept()}
            >
              {saving ? "Saving…" : "Accept"}
            </Button>
          </div>
        </div>
      </motion.div>
    </div>
  );
}
