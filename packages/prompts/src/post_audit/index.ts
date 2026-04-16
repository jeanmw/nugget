/**
 * Post-audit prompt composition.
 *
 * Exports a `postAuditPrompt` object the audit pipeline (Rust side) and the
 * eval runner both consume.
 */

import { PostAuditSchema, PostAuditJsonSchema } from "../schemas.js";
import type { AuditUserMessageInput } from "../types.js";
import { POST_AUDIT_SYSTEM_PROMPT } from "./system.md.js";
import { buildAuditUserMessage } from "./user_template.md.js";
import { POST_AUDIT_VERSION } from "./version.js";

export interface BuiltPrompt {
  system: string;
  user: string;
  jsonSchema: Record<string, unknown>;
}

export const postAuditPrompt = {
  id: "post_audit" as const,
  version: POST_AUDIT_VERSION,
  system: POST_AUDIT_SYSTEM_PROMPT,
  schema: PostAuditSchema,
  jsonSchema: PostAuditJsonSchema,
  build(input: AuditUserMessageInput): BuiltPrompt {
    return {
      system: POST_AUDIT_SYSTEM_PROMPT,
      user: buildAuditUserMessage(input),
      jsonSchema: PostAuditJsonSchema,
    };
  },
};

export { POST_AUDIT_SYSTEM_PROMPT, buildAuditUserMessage };
