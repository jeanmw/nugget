import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { check } from "@tauri-apps/plugin-updater";

interface UpdateStatus {
  current: string;
  min_required: string | null;
  update_required: boolean;
}

const POLL_MS = 5 * 60 * 1000;

/**
 * Banner that surfaces when the backend has flagged this build as
 * below the minimum required version. The kill-switch is server-side
 * (every /v1/proxy/* call returns 426 from a stale build); this
 * banner gives the user a heads-up before they hit that wall mid-call.
 */
export default function UpdateBanner(): JSX.Element | null {
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  const [installing, setInstalling] = useState(false);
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
    setInstalling(true);
    setError(null);
    try {
      const update = await check();
      if (update?.available) {
        await update.downloadAndInstall();
        // downloadAndInstall typically triggers an app restart on success
      } else {
        setError("No update package available yet — try again in a few minutes.");
      }
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(msg);
    } finally {
      setInstalling(false);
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
        disabled={installing}
        className="rounded bg-black px-3 py-1 text-xs font-medium text-amber-100 hover:bg-neutral-900 disabled:opacity-50"
      >
        {installing ? "Installing…" : "Install update"}
      </button>
      {error && <span className="text-xs text-red-900">Error: {error}</span>}
    </div>
  );
}
