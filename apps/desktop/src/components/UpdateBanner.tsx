import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-shell";

interface UpdateStatus {
  current: string;
  min_required: string | null;
  update_required: boolean;
}

const POLL_MS = 5 * 60 * 1000;

/** Construct the public-R2 download URL for a given version + the running
 *  platform. The path pattern has been stable since beta.1 and is baked
 *  into release.yml's R2 upload step (`destination-dir: ${{ github.ref_name }}`),
 *  so deriving the URL here means there's a single source of truth — bump
 *  min_version on the backend and the download link is automatically right. */
function downloadUrlForVersion(version: string): string {
  const isMac =
    typeof navigator !== "undefined" &&
    /Mac|iPhone|iPad/i.test(navigator.platform);
  const filename = isMac
    ? `Nugget_${version}_universal.dmg`
    : `Nugget_${version}_x64_en-US.msi`;
  return `https://releases.nugget.rocks/v${version}/${filename}`;
}

/**
 * Banner that surfaces when the backend has flagged this build as below
 * the minimum required version. The kill-switch is server-side (every
 * /v1/proxy/* call returns 426 from a stale build); this banner gives
 * the user a heads-up before they hit that wall mid-call.
 *
 * "Install update" opens the platform-appropriate DMG/MSI in the user's
 * default browser — they download and reinstall manually. We do NOT use
 * tauri-plugin-updater because (a) its dynamic-endpoint URL pattern needs
 * a server-side handler R2 doesn't have, and (b) tauri-action's
 * latest.json publishing was unreliable. The OS-level signature on the
 * DMG (Apple Developer ID) and MSI (Azure Trusted Signing) provides
 * binary-integrity verification at install time.
 */
export default function UpdateBanner(): JSX.Element | null {
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  const [opening, setOpening] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    async function poll(): Promise<void> {
      try {
        const s = await invoke<UpdateStatus>("get_update_status");
        if (!cancelled) setStatus(s);
      } catch {
        // backend unreachable — fail open, don't display anything
      }
    }
    void poll();
    const id = window.setInterval(() => void poll(), POLL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, []);

  if (!status?.update_required) return null;

  async function handleInstall(): Promise<void> {
    if (!status?.min_required) {
      setError("Backend hasn't reported a minimum version yet — try again in a moment.");
      return;
    }
    setOpening(true);
    setError(null);
    try {
      await open(downloadUrlForVersion(status.min_required));
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(msg);
    } finally {
      setOpening(false);
    }
  }

  return (
    <div
      role="alert"
      className="fixed inset-x-0 top-0 z-50 flex items-center justify-center gap-3 bg-amber-500 px-4 py-2 text-sm text-black shadow"
    >
      <span>
        Update required — this build ({status.current}) is below the minimum supported version
        {status.min_required ? ` (${status.min_required})` : ""}. Sessions are blocked until you update.
      </span>
      <button
        type="button"
        onClick={handleInstall}
        disabled={opening}
        className="rounded bg-black px-3 py-1 text-xs font-medium text-amber-100 hover:bg-neutral-900 disabled:opacity-50"
      >
        {opening ? "Opening…" : "Download update"}
      </button>
      {error && <span className="text-xs text-red-900">Error: {error}</span>}
    </div>
  );
}
