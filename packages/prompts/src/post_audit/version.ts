/**
 * Post-audit prompt version — mirrored from `./version.json`.
 *
 * We mirror it into a TS constant so the library build doesn't need JSON
 * import attributes (which differ across Node versions). Any edit to
 * `version.json` should also update this file — see `docs/PROMPTS.md`.
 */
export const POST_AUDIT_VERSION = "0.1.0";
