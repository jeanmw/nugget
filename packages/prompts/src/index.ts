/**
 * @discovery/prompts — public barrel.
 *
 * Consumers (desktop Rust via JSON bridge, Hono backend, eval scripts) should
 * import from this file or from the sub-path exports declared in package.json.
 */

export * from "./types.js";
export * from "./schemas.js";

export { liveNudgePrompt, LIVE_NUDGE_SYSTEM_PROMPT, buildLiveUserMessage } from "./live_nudge/index.js";
export { postAuditPrompt, POST_AUDIT_SYSTEM_PROMPT, buildAuditUserMessage } from "./post_audit/index.js";
