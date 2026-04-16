/**
 * Live nudge prompt composition.
 *
 * Exports a `liveNudgePrompt` object the coach loop (Rust side) and the
 * eval runner both consume. `build()` takes a runtime input and returns a
 * ready-to-send { system, user, jsonSchema } triple.
 */

import { LiveNudgeSchema, LiveNudgeJsonSchema } from "../schemas.js";
import type { LiveUserMessageInput } from "../types.js";
import { LIVE_NUDGE_SYSTEM_PROMPT } from "./system.md.js";
import { buildLiveUserMessage } from "./user_template.md.js";
import { LIVE_NUDGE_VERSION } from "./version.js";

export interface BuiltPrompt {
  system: string;
  user: string;
  jsonSchema: Record<string, unknown>;
}

export const liveNudgePrompt = {
  id: "live_nudge" as const,
  version: LIVE_NUDGE_VERSION,
  system: LIVE_NUDGE_SYSTEM_PROMPT,
  schema: LiveNudgeSchema,
  jsonSchema: LiveNudgeJsonSchema,
  build(input: LiveUserMessageInput): BuiltPrompt {
    return {
      system: LIVE_NUDGE_SYSTEM_PROMPT,
      user: buildLiveUserMessage(input),
      jsonSchema: LiveNudgeJsonSchema,
    };
  },
};

export { LIVE_NUDGE_SYSTEM_PROMPT, buildLiveUserMessage };
