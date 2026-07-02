import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-shell";
import {
  checkForUpdate,
  downloadUpdate,
  installAndRelaunch,
  type AvailableUpdate,
} from "@/lib/updates";

interface UpdateStatus {
  current: string;
  min_required: string | null;
  update_required: boolean;
}

// The backend floor (force/kill-switch) is cheap + cached server-side, so
// poll it often. The updater manifest is re-checked far less frequently —
// once we've staged a build we stop re-checking until next launch.
const STATUS_POLL_MS = 5 * 60 * 1000;
const UPDATE_CHECK_MS = 6 * 60 * 60 * 1000;

type Phase =
  | "idle" // nothing staged (or still checking/downloading silently)
  | "downloading"
  | "ready" // staged, awaiting restart
  | "restarting"
  | "deferred" // restart requested while a call was recording
  | "fallback"; // in-place path unavailable — offer manual download

/** Construct the public-R2 download URL for the browser-redirect fallback.
 *  Mirrors the per-version path CI uploads to (`/v<version>/`). Windows is
 *  the NSIS setup .exe now (per-user, silent), not the old MSI. */
function downloadUrlForVersion(version: string): string {
  const isMac =
    typeof navigator !== "undefined" &&
    /Mac|iPhone|iPad/i.test(navigator.platform);
  const filename = isMac
    ? `Nugget_${version}_universal.dmg`
    : `Nugget_${version}_x64-setup.exe`;
  return `https://releases.nugget.rocks/v${version}/${filename}`;
}

/**
 * Surfaces app updates. Two signals overlay here:
 *
 *  1. **In-place updater** (`@tauri-apps/plugin-updater`, via `lib/updates`):
 *     check the static `latest.json` → download in the background → offer
 *     "restart to apply". The relaunch is user-timed and `installAndRelaunch`
 *     refuses to fire mid-call, so it can never truncate a live recording.
 *  2. **Backend `min_version` floor** (`get_update_status`): the server-side
 *     force/kill-switch. When this build drops below it the prompt becomes
 *     non-dismissible, and if the in-place path is unavailable we fall back
 *     to opening the signed installer in the browser (the prior behavior).
 */
export default function UpdateBanner(): JSX.Element | null {
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  const [phase, setPhase] = useState<Phase>("idle");
  const [pct, setPct] = useState<number | null>(null);
  const [dismissed, setDismissed] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const updateRef = useRef<AvailableUpdate | null>(null);

  const required = status?.update_required ?? false;

  // ── Backend floor poll (force/kill-switch heads-up) ──────────────
  useEffect(() => {
    let cancelled = false;
    async function poll(): Promise<void> {
      try {
        const s = await invoke<UpdateStatus>("get_update_status");
        if (!cancelled) setStatus(s);
      } catch {
        // backend unreachable — fail open, leave the floor unknown
      }
    }
    void poll();
    const id = window.setInterval(() => void poll(), STATUS_POLL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, []);

  // ── In-place updater: check → background download → ready ─────────
  useEffect(() => {
    let cancelled = false;
    async function run(): Promise<void> {
      // Once a build is staged (or mid-download) we don't re-check; the
      // user restarts when ready, or next launch re-offers.
      if (updateRef.current) return;
      const update = await checkForUpdate();
      if (cancelled || !update) return;
      updateRef.current = update;
      setPhase("downloading");
      const ok = await downloadUpdate(update, (p) => {
        if (cancelled) return;
        if (p.phase === "progress" && p.contentLength) {
          setPct(Math.min(100, Math.round((p.downloaded / p.contentLength) * 100)));
        } else if (p.phase === "finished") {
          setPct(100);
        }
      });
      if (cancelled) return;
      setPhase(ok ? "ready" : "fallback");
    }
    void run();
    const id = window.setInterval(() => void run(), UPDATE_CHECK_MS);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, []);

  const handleRestart = useCallback(async (): Promise<void> => {
    const update = updateRef.current;
    if (!update) return;
    setError(null);
    setPhase("restarting");
    const outcome = await installAndRelaunch(update);
    if (outcome === "installing") return; // process is handing over
    if (outcome === "deferred_active_session") {
      setPhase("deferred");
      return;
    }
    // failed: drop to manual download if it's required, else let the user retry
    if (required) {
      setPhase("fallback");
    } else {
      setPhase("ready");
      setError("Couldn't install the update — try again, or download it manually.");
    }
  }, [required]);

  const handleBrowserDownload = useCallback(async (): Promise<void> => {
    // Prefer the latest version the manifest advertised; fall back to the
    // backend floor only when the manifest was unreachable (updateRef unset).
    // The reverse order sent a below-floor user to the *minimum* build even
    // when a newer one was known, which re-prompts them on next launch.
    const version = updateRef.current?.version ?? status?.min_required ?? null;
    if (!version) {
      setError("No version to download yet — try again in a moment.");
      return;
    }
    setError(null);
    void invoke("record_update_accepted").catch(() => {});
    try {
      await open(downloadUrlForVersion(version));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [status]);

  // Required builds can't dismiss; optional "ready"/"fallback" can.
  const showReady = phase === "ready" && (required || !dismissed);
  // "fallback" means the in-place path actually failed after an update was
  // found — offer the manual download for optional updates too, or an optional
  // update that can't self-install strands the user silently on the old build.
  // "idle" only warrants the manual path when required (below the floor); for
  // optional builds "idle" just means "nothing found / still checking".
  const showFallback =
    (phase === "fallback" || (required && phase === "idle")) &&
    (required || !dismissed) &&
    !showReady;
  const showDownloading = phase === "downloading" && required;

  if (
    !showReady &&
    !showFallback &&
    !showDownloading &&
    phase !== "restarting" &&
    phase !== "deferred"
  ) {
    return null;
  }

  // Optional updates get a calm style; required (force) keeps the urgent amber.
  const urgent = required;
  const wrap = urgent
    ? "bg-amber-500 text-black"
    : "bg-surface-2 text-text-primary border-b border-border-subtle";
  const btn = urgent
    ? "bg-black text-amber-100 hover:bg-neutral-900"
    : "bg-brand text-white hover:opacity-90";

  return (
    <div
      role="alert"
      className={`flex items-center justify-center gap-3 px-4 py-2 text-sm shadow ${wrap}`}
    >
      {phase === "restarting" && <span>Restarting Nugget to finish updating…</span>}

      {phase === "deferred" && (
        <>
          <span>Update staged — Nugget will apply it after your current call.</span>
          <button
            type="button"
            onClick={() => void handleRestart()}
            className={`rounded px-3 py-1 text-xs font-medium ${btn}`}
          >
            Restart now
          </button>
        </>
      )}

      {showDownloading && (
        <span>
          Downloading required update{pct !== null ? ` — ${pct}%` : "…"}
        </span>
      )}

      {showReady && (
        <>
          <span>
            {urgent
              ? `Update required — restart to install ${updateRef.current?.version ?? ""}.`
              : `Update ready (${updateRef.current?.version ?? ""}) — restart to apply.`}
          </span>
          <button
            type="button"
            onClick={() => void handleRestart()}
            className={`rounded px-3 py-1 text-xs font-medium ${btn}`}
          >
            Restart &amp; update
          </button>
          {!urgent && (
            <button
              type="button"
              onClick={() => setDismissed(true)}
              className="rounded px-2 py-1 text-xs text-text-muted hover:text-text-primary"
            >
              Later
            </button>
          )}
        </>
      )}

      {showFallback && (
        <>
          <span>
            {urgent
              ? `Update available — this build (${status?.current}) is below the required version${status?.min_required ? ` (${status.min_required})` : ""}.`
              : `Update available${updateRef.current?.version ? ` (${updateRef.current.version})` : ""} — download to update.`}
          </span>
          <button
            type="button"
            onClick={() => void handleBrowserDownload()}
            className={`rounded px-3 py-1 text-xs font-medium ${btn}`}
          >
            Download update
          </button>
          {!urgent && (
            <button
              type="button"
              onClick={() => setDismissed(true)}
              className="rounded px-2 py-1 text-xs text-text-muted hover:text-text-primary"
            >
              Later
            </button>
          )}
        </>
      )}

      {error && <span className="text-xs text-red-700">{error}</span>}
    </div>
  );
}
