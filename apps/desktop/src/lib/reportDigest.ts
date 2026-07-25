import { toBullets } from "./bullets";
import type { Audit, AuditHighlight, FlexObservation } from "./types";

/** One scannable claim in the digest: the punchy line, the quote that
 *  grounds it, and the commentary broken into bullets for expand-on-click. */
export interface DigestBullet {
  text: string;
  /** Empty string when the audit carried no quote for this item. */
  quote: string;
  detail: string[];
}

/** The mode-agnostic digest the report opens with. Deliberately carries no
 *  scores — flex shares this shape and must stay rubric-less, so there is no
 *  field here for a score to leak into. Stats live in the Deeper report,
 *  rendered by each mode's own component. */
export interface ReportDigestModel {
  bigPicture: string;
  wins: DigestBullet[];
  improvements: DigestBullet[];
  askNextTime: string[];
}

function fromHighlight(h: AuditHighlight | FlexObservation): DigestBullet {
  return {
    text: h.headline,
    quote: h.quote ?? "",
    detail: toBullets(h.commentary ?? ""),
  };
}

/** Every audit shape exposes win/miss items, but flex names them
 *  `observations` and adds a `neutral` kind that is context, not coaching. */
function items(audit: Audit): (AuditHighlight | FlexObservation)[] {
  return audit.mode === "flex" ? audit.observations : audit.highlights;
}

/** Discovery/sales/fundraising recommend *questions*; custom and flex
 *  recommend *steps*. Both fill the same block. */
function askNextTime(audit: Audit): string[] {
  return audit.mode === "custom" || audit.mode === "flex"
    ? (audit.recommendedNextSteps ?? [])
    : (audit.recommendedNextQuestions ?? []);
}

export function toDigest(audit: Audit): ReportDigestModel {
  const all = items(audit) ?? [];
  return {
    bigPicture: audit.headline ?? "",
    wins: all.filter((h) => h.kind === "win").map(fromHighlight),
    improvements: all.filter((h) => h.kind === "miss").map(fromHighlight),
    askNextTime: askNextTime(audit),
  };
}
