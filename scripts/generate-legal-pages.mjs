// Generates site/privacy.html and site/terms.html from the canonical legal
// text in apps/desktop/src/lib/legal.ts, so the public marketing-site pages
// can never drift from what the app shows in its acceptance gate.
//
// legal.ts is the SINGLE SOURCE OF TRUTH. After any edit to TOS_TEXT /
// PP_TEXT / the version constants, run:  pnpm legal:generate
// and commit the regenerated pages. CI (.github/workflows/ci.yml) re-runs
// this and fails if the committed pages are stale (git diff --exit-code),
// so forgetting to regenerate is caught before merge.
//
// Output is deterministic (no timestamps) so the CI diff is stable.

import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const legalPath = join(root, "apps/desktop/src/lib/legal.ts");
const src = readFileSync(legalPath, "utf8");

function extractText(name) {
  const m = src.match(new RegExp("export const " + name + " = `([\\s\\S]*?)`;"));
  if (!m || m[1].trim().length < 100) {
    throw new Error(`generate-legal-pages: could not extract ${name} from legal.ts`);
  }
  return m[1];
}

function extractVersion(name) {
  const m = src.match(new RegExp('export const ' + name + ' = "([^"]+)"'));
  if (!m) throw new Error(`generate-legal-pages: could not extract ${name}`);
  return m[1];
}

const tos = extractText("TOS_TEXT");
const pp = extractText("PP_TEXT");
const tosVersion = extractVersion("CURRENT_TOS_VERSION");
const ppVersion = extractVersion("CURRENT_PP_VERSION");

function escapeHtml(s) {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}

const GENERATED_NOTE =
  "<!-- AUTO-GENERATED from apps/desktop/src/lib/legal.ts by scripts/generate-legal-pages.mjs.\n" +
  "     DO NOT EDIT BY HAND. Run `pnpm legal:generate` after editing legal.ts. -->\n";

function renderPage({ docTitle, version, bodyText, otherHref, otherLabel }) {
  const lines = bodyText.split("\n");
  // Line 0 is "NUGGET", line 1 the doc heading, line 2 "Last Updated: …".
  const updated = (lines[2] ?? "").trim();
  const body = lines.slice(3).join("\n");
  return (
    GENERATED_NOTE +
    `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>Nugget — ${docTitle}</title>
<meta name="description" content="Nugget ${docTitle} (${version}).">
<meta name="robots" content="index, follow">
<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
<link href="https://fonts.googleapis.com/css2?family=Playfair+Display:wght@400;700;900&family=Inter:wght@400;500;600&display=swap" rel="stylesheet">
<style>
  *,*::before,*::after{margin:0;padding:0;box-sizing:border-box}
  :root{
    --gold-bright:#e8b931;--gold-mid:#c9982a;
    --surface-0:#0c0a07;--surface-1:#151209;
    --text-primary:#f5f0e4;--text-muted:#bfb59a;--text-faint:#7d7460;
    --border-subtle:rgba(232,185,49,.08);
    --font-display:'Playfair Display',Georgia,serif;
    --font-body:'Inter',-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;
  }
  html{scroll-behavior:smooth}
  body{font-family:var(--font-body);background:var(--surface-0);color:var(--text-primary);-webkit-font-smoothing:antialiased;line-height:1.7}
  header{position:sticky;top:0;z-index:10;display:flex;align-items:center;justify-content:space-between;
    padding:1.1rem 1.5rem;border-bottom:1px solid var(--border-subtle);background:rgba(12,10,7,.85);backdrop-filter:blur(10px)}
  .brand{font-family:var(--font-display);font-weight:900;font-size:1.2rem;letter-spacing:.02em;color:var(--gold-bright);text-decoration:none}
  .back{font-size:.85rem;color:var(--text-faint);text-decoration:none}
  .back:hover{color:var(--gold-mid)}
  main{max-width:50rem;margin:0 auto;padding:3rem 1.5rem 5rem}
  h1{font-family:var(--font-display);font-weight:700;font-size:2rem;margin-bottom:.35rem}
  .updated{color:var(--text-faint);font-size:.85rem;margin-bottom:2.5rem}
  .doc{white-space:pre-wrap;word-wrap:break-word;overflow-wrap:break-word;color:var(--text-muted);font-size:.95rem}
  .foot{margin-top:2.5rem;padding-top:1.5rem;border-top:1px solid var(--border-subtle);font-size:.85rem;color:var(--text-faint)}
  .foot a{color:var(--gold-mid);text-decoration:none}
  .foot a:hover{text-decoration:underline}
</style>
</head>
<body>
<header>
  <a class="brand" href="/">nugget</a>
  <a class="back" href="/">&#8592; nugget.rocks</a>
</header>
<main>
  <h1>${escapeHtml(docTitle)}</h1>
  <p class="updated">${escapeHtml(updated)}</p>
  <div class="doc">${escapeHtml(body)}</div>
  <p class="foot">See also the <a href="${otherHref}">${otherLabel}</a>. Questions: <a href="mailto:howdy@nugget.rocks">howdy@nugget.rocks</a>.</p>
</main>
</body>
</html>
`
  );
}

writeFileSync(
  join(root, "site/terms.html"),
  renderPage({
    docTitle: "Terms of Service",
    version: tosVersion,
    bodyText: tos,
    otherHref: "/privacy",
    otherLabel: "Privacy Policy",
  }),
);
writeFileSync(
  join(root, "site/privacy.html"),
  renderPage({
    docTitle: "Privacy Policy",
    version: ppVersion,
    bodyText: pp,
    otherHref: "/terms",
    otherLabel: "Terms of Service",
  }),
);

console.log(
  `generate-legal-pages: wrote site/terms.html (TOS ${tosVersion}) and site/privacy.html (PP ${ppVersion}).`,
);
