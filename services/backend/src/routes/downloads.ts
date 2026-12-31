import { Hono } from 'hono';
import type { MinVersionService } from '../services/min_version.service.js';

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function createDownloadsRoutes({
  minVersion,
}: {
  minVersion: MinVersionService;
}): Hono {
  const app = new Hono();

  app.get('/', (c) => {
    const { value: version, updatedAt } = minVersion.get();
    // Always reflect the live floor — this page is the "what should I be
    // running" surface, so a stale cached copy is worse than a fresh read.
    c.header('Cache-Control', 'no-store');
    return c.html(renderDownloadsPage(version, updatedAt));
  });

  return app;
}

function renderDownloadsPage(version: string, updatedAt: number): string {
  // The current minimum/recommended version doubles as "latest": the
  // release checklist bumps `min_version` to each new tag once the
  // artifacts are confirmed live in R2 (docs/DISTRIBUTION.md), so this
  // is the newest build we're telling testers to run. R2 paths are
  // version-pinned under a `v`-prefixed directory.
  const base = `https://github.com/jeanmw/discovery/releases/download/v${version}`;
  const macUrl = `${base}/Nugget_${version}_universal.dmg`;
  const winUrl = `${base}/Nugget_${version}_x64-setup.exe`;
  const v = escapeHtml(version);
  const macHref = escapeHtml(macUrl);
  const winHref = escapeHtml(winUrl);
  const setAt = updatedAt ? new Date(updatedAt).toISOString() : 'unknown';

  return `<!doctype html>
<html lang="en"><head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<meta name="robots" content="noindex" />
<title>Download Nugget</title>
<style>
  :root { color-scheme: light; }
  body {
    font-family: -apple-system, ui-sans-serif, system-ui, sans-serif;
    margin: 0; min-height: 100vh; display: flex; align-items: center;
    justify-content: center; background: #fafafa; color: #111;
  }
  .card {
    width: 100%; max-width: 440px; margin: 24px; padding: 32px 28px;
    background: #fff; border: 1px solid #eee; border-radius: 14px;
    box-shadow: 0 1px 3px rgba(0,0,0,0.04);
  }
  h1 { margin: 0 0 2px; font-size: 22px; letter-spacing: -0.01em; }
  .sub { color: #666; font-size: 13px; margin: 0 0 22px; }
  .version { font-weight: 600; color: #111; }
  .dl { display: flex; flex-direction: column; gap: 10px; }
  .row { display: flex; gap: 8px; align-items: stretch; }
  .row a.btn { flex: 1; }
  a.btn {
    display: flex; align-items: center; justify-content: space-between;
    padding: 14px 16px; border-radius: 10px; text-decoration: none;
    border: 1px solid #e3e3e3; background: #111; color: #fff;
    font-size: 15px; font-weight: 600; transition: opacity 0.12s ease;
  }
  a.btn:hover { opacity: 0.88; }
  a.btn .os { font-weight: 600; }
  a.btn .arch { font-weight: 400; font-size: 12px; opacity: 0.7; }
  button.copy {
    flex: 0 0 auto; padding: 0 14px; border-radius: 10px; cursor: pointer;
    border: 1px solid #e3e3e3; background: #fff; color: #111;
    font: inherit; font-size: 13px; font-weight: 600;
    transition: background 0.12s ease, color 0.12s ease, border-color 0.12s ease;
  }
  button.copy:hover { background: #f4f4f4; }
  button.copy.copied { background: #0a7c2f; color: #fff; border-color: #0a7c2f; }
  .note { color: #888; font-size: 12px; line-height: 1.5; margin-top: 20px; }
  code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12px; }
</style>
</head>
<body>
  <div class="card">
    <h1>Download Nugget</h1>
    <p class="sub">Latest build: <span class="version">${v}</span></p>
    <div class="dl">
      <div class="row">
        <a class="btn" href="${macHref}">
          <span class="os">macOS</span>
          <span class="arch">Apple Silicon + Intel · .dmg</span>
        </a>
        <button class="copy" type="button" data-copy="${macHref}" aria-label="Copy macOS download link">Copy</button>
      </div>
      <div class="row">
        <a class="btn" href="${winHref}">
          <span class="os">Windows</span>
          <span class="arch">x64 · installer</span>
        </a>
        <button class="copy" type="button" data-copy="${winHref}" aria-label="Copy Windows download link">Copy</button>
      </div>
    </div>
    <p class="note">
      Beta build — for invited testers. After installing, paste your
      invite code on first launch. Version published ${escapeHtml(setAt)}.
    </p>
  </div>
  <script>
    document.addEventListener('click', function (e) {
      var btn = e.target.closest('[data-copy]');
      if (!btn) return;
      navigator.clipboard.writeText(btn.getAttribute('data-copy')).then(function () {
        var original = btn.textContent;
        btn.textContent = 'Copied';
        btn.classList.add('copied');
        setTimeout(function () {
          btn.textContent = original;
          btn.classList.remove('copied');
        }, 1400);
      });
    });
  </script>
</body></html>`;
}
