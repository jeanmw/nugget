import { check, Update, type DownloadEvent } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { invoke } from "@tauri-apps/api/core";
import { hasActiveSession } from "./ipc";

/**
 * In-place auto-update orchestration. The flow the UI drives is:
 *   checkForUpdate() → downloadUpdate() (background) → installAndRelaunch().
 *
 * The manifest is the static `latest.json` on R2 configured in
 * tauri.conf.json; the plugin verifies its minisign signature against the
 * embedded pubkey before installing. Everything here fails open — any
 * error returns a benign value so `UpdateBanner` can fall back to the
 * browser-redirect download path. Telemetry is Rust-only, so the
 * `record_update_*` commands route events back to the backend (no
 * content, just stage/outcome).
 */

type UpdateStage = "check" | "download" | "install";

function recordFailed(stage: UpdateStage): void {
  void invoke("record_update_failed", { stage }).catch(() => {});
}

export interface AvailableUpdate {
  version: string;
  notes: string | null;
  /** The live plugin handle. Must stay alive from download() through
   *  install() — it owns the staged bytes (an rid on the Rust side). */
  handle: Update;
}

/**
 * Check the manifest for a newer signed build. Resolves to `null` when
 * already up to date OR when the manifest is unreachable — the caller
 * treats both as "nothing to offer in-place" and may fall back to the
 * browser-redirect banner.
 */
export async function checkForUpdate(): Promise<AvailableUpdate | null> {
  try {
    const update = await check();
    if (!update) return null;
    return { version: update.version, notes: update.body ?? null, handle: update };
  } catch {
    recordFailed("check");
    return null;
  }
}

export type DownloadProgress =
  | { phase: "started"; contentLength: number | null }
  | { phase: "progress"; downloaded: number; contentLength: number | null }
  | { phase: "finished" };

/**
 * Download the update bundle in the background. Resolves `true` on
 * success; the bytes are held by the `Update` handle for install(). On
 * failure resolves `false` (caller falls back to browser-redirect).
 */
export async function downloadUpdate(
  update: AvailableUpdate,
  onProgress?: (p: DownloadProgress) => void,
): Promise<boolean> {
  try {
    let contentLength: number | null = null;
    let downloaded = 0;
    await update.handle.download((event: DownloadEvent) => {
      switch (event.event) {
        case "Started":
          contentLength = event.data.contentLength ?? null;
          onProgress?.({ phase: "started", contentLength });
          break;
        case "Progress":
          downloaded += event.data.chunkLength;
          onProgress?.({ phase: "progress", downloaded, contentLength });
          break;
        case "Finished":
          onProgress?.({ phase: "finished" });
          break;
      }
    });
    void invoke("record_update_downloaded").catch(() => {});
    return true;
  } catch {
    recordFailed("download");
    return false;
  }
}

export type InstallOutcome = "installing" | "deferred_active_session" | "failed";

/**
 * Install the staged update and relaunch — UNLESS a call is recording,
 * in which case defer (`deferred_active_session`): a mid-call relaunch
 * would truncate the session, which is far worse than waiting. On success
 * the process relaunches and control never returns to the caller.
 */
export async function installAndRelaunch(
  update: AvailableUpdate,
): Promise<InstallOutcome> {
  if (await hasActiveSession()) return "deferred_active_session";
  try {
    void invoke("record_update_accepted").catch(() => {});
    await update.handle.install();
    void invoke("record_update_installed").catch(() => {});
    await relaunch();
    return "installing";
  } catch {
    recordFailed("install");
    return "failed";
  }
}
