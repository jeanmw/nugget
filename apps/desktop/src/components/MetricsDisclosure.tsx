import { useEffect, useState } from "react";
import Button from "@/components/Button";
import { getSettings, updateSettings } from "@/lib/ipc";

interface PrivacyShape {
  share_anonymized_metrics?: boolean;
  metrics_disclosure_acknowledged?: boolean;
}

export default function MetricsDisclosure(): JSX.Element | null {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let cancelled = false;
    getSettings()
      .then((raw) => {
        if (cancelled) return;
        const privacy = (raw as { privacy?: PrivacyShape }).privacy ?? {};
        if (!privacy.metrics_disclosure_acknowledged) {
          setOpen(true);
        }
      })
      .catch((e) => console.error("[MetricsDisclosure] getSettings failed", e));
    return (): void => {
      cancelled = true;
    };
  }, []);

  async function persist(keepOn: boolean): Promise<void> {
    setBusy(true);
    try {
      await updateSettings({
        privacy: {
          share_anonymized_metrics: keepOn,
          metrics_disclosure_acknowledged: true,
        },
      });
      setOpen(false);
    } catch (e) {
      console.error("[MetricsDisclosure] save failed", e);
    } finally {
      setBusy(false);
    }
  }

  if (!open) return null;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 backdrop-blur-sm">
      <div className="mx-4 max-w-md rounded-2xl border border-border-subtle bg-surface-1 p-6 shadow-2xl">
        <h2 className="font-serif text-2xl text-text-primary">
          Help improve Discovery
        </h2>
        <p className="mt-3 text-sm text-text-secondary">
          Discovery sends anonymous usage metrics — counts, durations,
          and error codes — to help us prioritise what to build next.
        </p>
        <ul className="mt-3 list-disc pl-5 text-sm text-text-secondary">
          <li>No transcripts, audit text, or nudge content.</li>
          <li>No participant names or meeting titles.</li>
          <li>No API keys or model output.</li>
          <li>You can change this any time in Settings → Privacy.</li>
        </ul>
        <div className="mt-6 flex justify-end gap-2">
          <Button
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={(): void => {
              void persist(false);
            }}
          >
            Turn off
          </Button>
          <Button
            variant="primary"
            size="sm"
            disabled={busy}
            onClick={(): void => {
              void persist(true);
            }}
          >
            Keep on
          </Button>
        </div>
      </div>
    </div>
  );
}
