import { invoke } from "@tauri-apps/api/core";
import type {
  AllApiKeyStatus,
  ApiKeyProvider,
  AskProvider,
  Audit,
  Session,
  SessionAskRow,
  SessionDetail,
  SessionId,
  SessionSummary,
} from "./types";

export async function startSession(params: {
  title?: string;
}): Promise<Session> {
  return invoke<Session>("start_session", { params });
}

export async function stopSession(id: SessionId): Promise<Session> {
  return invoke<Session>("stop_session", { id });
}

export async function getSession(id: SessionId): Promise<SessionDetail> {
  return invoke<SessionDetail>("get_session", { id });
}

export async function listSessions(): Promise<SessionSummary[]> {
  return invoke<SessionSummary[]>("list_sessions");
}

export async function deleteSession(id: SessionId): Promise<void> {
  await invoke("delete_session", { id });
}

export async function updateSessionTitle(
  id: SessionId,
  title: string,
): Promise<void> {
  await invoke("update_session_title", { id, title });
}

export async function dismissGuidanceCard(cardId: number): Promise<void> {
  await invoke("dismiss_guidance_card", { cardId });
}

export async function askSession(params: {
  sessionId: SessionId;
  question: string;
  provider: AskProvider;
  model: string;
}): Promise<SessionAskRow> {
  return invoke<SessionAskRow>("ask_session", {
    sessionId: params.sessionId,
    question: params.question,
    provider: params.provider,
    model: params.model,
  });
}

/**
 * Export a session to a file on disk. The frontend picks `destPath`
 * via the dialog plugin's `save()`; the backend writes the formatted
 * content. Supported formats are the string IDs the Rust side knows:
 *   - "transcript_md" — readable transcript with speakers + timestamps
 *   - "audit_md"      — the Methodology Audit rendered as markdown
 *   - "both_md"       — audit first, then transcript, concatenated
 *   - "transcript_json" — raw utterances as JSON
 */
export type ExportFormat =
  | "transcript_md"
  | "audit_md"
  | "both_md"
  | "transcript_json";

export async function exportSession(
  id: SessionId,
  format: ExportFormat,
  destPath: string,
): Promise<void> {
  await invoke("export_session", { id, format, destPath });
}

export async function shareSession(
  id: SessionId,
  audience: "anyone_with_link" | "workspace",
): Promise<{ url: string }> {
  return invoke<{ url: string }>("share_session", { id, audience });
}

export async function getSettings(): Promise<Record<string, unknown>> {
  return invoke<Record<string, unknown>>("get_settings");
}

export async function updateSettings(
  patch: Record<string, unknown>,
): Promise<void> {
  await invoke("update_settings", { patch });
}

export async function saveApiKey(
  provider: ApiKeyProvider,
  key: string,
): Promise<void> {
  await invoke("save_api_key", { provider, key });
}

export async function getApiKeyStatus(): Promise<AllApiKeyStatus> {
  return invoke<AllApiKeyStatus>("get_api_key_status");
}

export async function getAudit(id: SessionId): Promise<Audit> {
  return invoke<Audit>("get_audit", { id });
}

export async function startFileSession(filePath: string): Promise<string> {
  return invoke<string>("start_file_session", { filePath });
}

export async function stopFileSession(sessionId: string): Promise<void> {
  await invoke("stop_file_session", { sessionId });
}

export async function startLiveSession(): Promise<string> {
  return invoke<string>("start_live_session");
}

export async function stopLiveSession(sessionId: string): Promise<void> {
  await invoke("stop_live_session", { sessionId });
}
