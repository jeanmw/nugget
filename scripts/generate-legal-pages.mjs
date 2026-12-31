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
<link rel="icon" href="/assets/favicon.svg" type="image/svg+xml">
<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
<link href="https://fonts.googleapis.com/css2?family=Fraunces:opsz,wght@9..144,400..600&family=Instrument+Sans:wght@400..600&display=swap" rel="stylesheet">
<style>
  *,*::before,*::after{margin:0;padding:0;box-sizing:border-box}
  :root{
    --bg:#fbf7f0;--card:#fff;--ink:#1b160f;--body:#574f45;--muted:#8c8275;
    --accent:#e8a828;--accent-press:#c9861c;--line:rgba(27,22,15,.10);
    --font-display:'Fraunces','Iowan Old Style',Georgia,serif;
    --font-body:'Instrument Sans',-apple-system,BlinkMacSystemFont,'Segoe UI',system-ui,sans-serif;
  }
  html{scroll-behavior:smooth}
  body{font-family:var(--font-body);background:var(--bg);color:var(--body);-webkit-font-smoothing:antialiased;line-height:1.7}
  header{position:sticky;top:0;z-index:10;display:flex;align-items:center;justify-content:space-between;
    padding:1rem 1.5rem;border-bottom:1px solid var(--line);background:rgba(251,247,240,.85);backdrop-filter:blur(10px);-webkit-backdrop-filter:blur(10px)}
  .brand{display:inline-flex;align-items:center;gap:.5rem;font-family:var(--font-display);font-weight:600;font-size:1.25rem;letter-spacing:-.02em;color:var(--ink);text-decoration:none}
  .brand svg{width:22px;height:22px;color:var(--accent)}
  .back{font-size:.85rem;color:var(--muted);text-decoration:none}
  .back:hover{color:var(--ink)}
  main{max-width:50rem;margin:0 auto;padding:3rem 1.5rem 5rem}
  h1{font-family:var(--font-display);font-weight:600;font-size:2.1rem;color:var(--ink);letter-spacing:-.02em;margin-bottom:.35rem}
  .updated{color:var(--muted);font-size:.85rem;margin-bottom:2.5rem}
  .doc{white-space:pre-wrap;word-wrap:break-word;overflow-wrap:break-word;color:var(--body);font-size:.95rem}
  .foot{margin-top:2.5rem;padding-top:1.5rem;border-top:1px solid var(--line);font-size:.85rem;color:var(--muted)}
  .foot a{color:var(--accent-press);text-decoration:none}
  .foot a:hover{text-decoration:underline}
</style>
</head>
<body>
<header>
  <a class="brand" href="/"><svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M6.5 7.5C8 4.2 12.5 3 16 5c3.2 1.8 4.6 5.2 3.4 8.4-1.3 3.6-4.2 6.4-8 6.5-3.3.1-6-1.8-6.7-4.8-.6-2.6.2-5.2 1.8-7.6z"/></svg>nugget</a>
  <a class="back" href="/">&#8592; Nugget</a>
</header>
<main>
  <h1>${escapeHtml(docTitle)}</h1>
  <p class="updated">${escapeHtml(updated)}</p>
  <div class="doc">${escapeHtml(body)}</div>
  <p class="foot">See also the <a href="${otherHref}">${otherLabel}</a>. Questions: <a href="https://github.com/jeanmw/discovery/issues">open an issue on GitHub</a>.</p>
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
