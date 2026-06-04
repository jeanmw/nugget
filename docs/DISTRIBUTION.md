# Distribution plan

How we ship Nugget to users on macOS and Windows. This doc covers code signing, notarization, auto-update, release infrastructure, build revocation, and the rollout sequence. Read this before the first external release.

## The TL;DR

- **Both platforms ship as signed, notarized/reputation-built installers hosted on our own site** (Cloudflare R2 + custom domain — not the Mac App Store or Microsoft Store).
- **Beta and later use the managed model proxy** at `services/backend/src/routes/proxy.ts`. LLM keys are server-held; the desktop never sees an API key. Beta builds do NOT include a BYO-key UI.
- **Auto-update via Tauri's updater plugin**, backed by a signed JSON manifest on R2.
- **Build revocation is two layers**: per-install allowlist (kicks one tester) and a server-side `min_version` floor (rotates everyone below it into the Update modal on next proxy call). Both edited via the admin dashboard.
- **Release builds run in GitHub Actions** (`.github/workflows/release.yml`) on tagged commits — one job per platform, signed with secrets from the CI vault.
- **Cross-compile from a Mac:** you don't. The Windows job runs on a `windows-2022` GitHub-hosted runner. Push a tag from your Mac, CI does the Windows build. No local Windows machine needed.
- **Rollout is phased**: dogfood → private beta → public beta → GA, each gate has explicit criteria.

Estimated one-time setup cost: **~$10** (domain). Annual recurring: **~$240** (Apple Developer + Azure Trusted Signing + R2). See `Costs summary` at the bottom.

---

## Why not the Mac App Store or Microsoft Store?

- **App Store sandboxing on macOS breaks ScreenCaptureKit system audio** in ways that would require entitlements Apple doesn't reliably grant for third-party apps. Granola ships outside the App Store for the same reason.
- **Microsoft Store submission is possible** but adds review latency and forces MSIX packaging, which Tauri supports but isn't as mature as MSI/NSIS. Not worth the complexity for a pre-PMF app.
- **Direct distribution gives us faster iteration**, our own auto-updater (no store review wait), and full control over what the user sees. The cost is we have to handle signing and trust ourselves — covered below.

We can revisit Microsoft Store distribution in v2 if a distribution partner asks for it. Mac App Store is probably a hard no for the foreseeable future.

---

## macOS distribution

### Signing

- **Requirement:** Apple Developer Program membership ($99/year) → [developer.apple.com](https://developer.apple.com/programs/).
- **Certificate type:** "Developer ID Application" — for apps distributed outside the App Store. Generated once, stored in CI secrets.
- **Signing identity** is passed to Tauri via `tauri build` with `APPLE_SIGNING_IDENTITY` env var.
- **Hardened runtime is required** for notarization. Tauri enables it by default. We declare the entitlements in `apps/desktop/src-tauri/entitlements.plist`:
  - `com.apple.security.device.audio-input` — microphone
  - `com.apple.security.device.camera` — leave disabled (we never use the camera, rejection risk if enabled without justification)
  - `com.apple.security.cs.allow-unsigned-executable-memory` — **disabled**, unless a specific dep requires JIT
  - `com.apple.security.automation.apple-events` — **disabled**

### Notarization

Every signed macOS build must be **notarized by Apple** before Gatekeeper will let it launch cleanly. The flow:

1. Tauri `tauri build` produces a signed `.app` and `.dmg`.
2. We upload to Apple's notary service via `notarytool` (part of Xcode). This takes 1–15 minutes.
3. Apple either approves (we proceed) or rejects with a log. Common rejection causes: unsigned binaries inside the bundle, hardened runtime missing, entitlements mismatched.
4. We **staple** the notarization ticket into the `.dmg` with `xcrun stapler staple`, so Gatekeeper can verify offline.

CI setup:

- `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_SPECIFIC_PASSWORD` stored as GitHub Actions secrets (app-specific password, not the main Apple account password).
- Tauri's `tauri build` has built-in notarization support via the `APPLE_*` env vars — see [Tauri 2 macOS signing docs](https://v2.tauri.app/distribute/sign/macos/).

### Signing identity stability — the keychain ACL hazard

**The signing identity must stay constant across every release, or every user gets a keychain prompt on update.**

Nugget reads two secrets from the macOS keychain under service `com.nugget.app` in **release builds**: the per-user activation token (`auth-token`, `store/auth_token.rs`) and the AES-GCM DB master key (`db-encryption-key`, `store/crypto.rs`). macOS grants silent access to a keychain item based on the reading app's **designated requirement** (signing cert + Team ID + bundle id) — *not* the exact binary. As long as version N+1 satisfies the same designated requirement as version N, the OS treats them as the same app and the update reads the existing items silently (the normal Slack/1Password update experience).

Two — and only two — things break that continuity and force the **"Nugget wants to use your confidential information stored in 'com.nugget.app' in your keychain"** prompt on *every* installed user, once each:

1. **Changing the signing identity between releases** — rotating to a different Developer ID Application certificate or a different Team ID. The designated requirement changes, so the old keychain ACL no longer matches and macOS re-prompts. Our current identity is `Developer ID Application: Jean Weatherwax (9DXUQ2JYV6)`, Team ID `9DXUQ2JYV6`. Do not rotate it casually; if you must, expect (and warn testers about) a one-time prompt.
2. **Shipping an unsigned or ad-hoc-signed build** — e.g. a CI run where `APPLE_CERTIFICATE` / `APPLE_SIGNING_IDENTITY` was missing, or a locally-built (`pnpm build`) artifact handed to a tester. An ad-hoc signature has no stable designated requirement, so it matches nothing — same one-time prompt, plus it taints the ACL for the *next* properly-signed build too.

This is enforced implicitly by `tauri-action`: it signs with `APPLE_SIGNING_IDENTITY` and then notarizes via `APPLE_ID` / `APPLE_TEAM_ID`, and **notarization fails the build job if signing didn't succeed** — Apple will not notarize an unsigned or ad-hoc binary. So an unsigned/un-notarized macOS build cannot reach R2 (publish only runs if both build jobs succeed); the Windows MSI is signed via Azure Trusted Signing in the same step. (An earlier dedicated `Verify signing identity` gate was removed — it false-failed good releases on an artifact-path bug and added no protection `tauri-action` doesn't already give. The one gap it was meant to cover — a *valid but wrong* Team ID from a deliberate cert swap — is now a documented manual-care item, not an automated check. Keep `APPLE_SIGNING_IDENTITY` / `APPLE_TEAM_ID` pinned to `9DXUQ2JYV6`.)

**Developer note:** running a *locally-built release* binary (`pnpm build`) on the same Mac you use to dogfood the distributed DMG will collide on these keychain items, because the local build's signature differs from the CI Developer-ID one — each rewrite flips ACL ownership and the *other* build then prompts. `pnpm dev` is safe: debug builds keep both secrets on disk (`#[cfg(debug_assertions)]` in `auth_token.rs` / `crypto.rs`), never touching the keychain. For local testing, prefer `pnpm dev`; avoid running a local `pnpm build` alongside the installed release.

### Packaging

- **Format:** DMG (default Tauri bundle target for macOS). We ship a single universal binary (arm64 + x86_64) via `cargo build --target universal-apple-darwin` if Tauri supports it; otherwise two DMGs.
- **Icon:** `apps/desktop/src-tauri/icons/icon.icns` — real icon required before first release.
- **DMG background:** a clean Nugget background PNG with an Applications drag target. Design task.

### Auto-update

- **Mechanism:** Tauri Updater plugin ([`@tauri-apps/plugin-updater`](https://v2.tauri.app/plugin/updater/)).
- **Update manifest:** JSON file hosted on a stable URL (our CDN). Manifest shape:
  ```json
  {
    "version": "0.2.0",
    "notes": "...",
    "pub_date": "2026-05-01T00:00:00Z",
    "platforms": {
      "darwin-aarch64": { "signature": "<minisign>", "url": "https://releases.nugget.rocks/0.2.0/Nugget_0.2.0_aarch64.dmg" },
      "darwin-x86_64": { "signature": "...", "url": "..." }
    }
  }
  ```
- **Signature:** Tauri uses minisign (ed25519) for update-bundle signing, separate from the macOS codesign. We generate the keypair once, put the public key in `tauri.conf.json`, and keep the private key in CI secrets.
- **Check cadence:** on app launch + once every 6 hours while running. User is prompted before install.

### First-run trust

- Signed + notarized DMGs open without Gatekeeper warnings on first launch.
- macOS will still show a one-time "Downloaded from the internet" dialog — normal and expected.
- Permissions (Screen Recording, Microphone) still need to be granted manually — no workaround.

### macOS costs

- Apple Developer Program: **$99/year**
- Everything else (notarization, hosting, minisign): free or covered by existing infra

---

## Windows distribution

### Signing

- **Requirement:** a code-signing certificate from a trusted CA.
- **Two tiers:**
  - **Standard (OV) certificate** — ~$200–400/year. SmartScreen treats the app as untrusted initially; reputation builds over time as users download and run the app without flagging it.
  - **Extended Validation (EV) certificate** — ~$400–700/year. SmartScreen trusts the binary immediately. Requires a hardware token (USB HSM) that the CA ships you, which complicates CI because the token has to be plugged into a signing machine.
- **Recommended for v1:** **OV cert via SSL.com, DigiCert, or Sectigo.** Cheaper, easier to use in CI, and reputation builds in a few weeks for a normal-volume app. Upgrade to EV if SmartScreen warnings become a real user-reported problem.
- **Alternative: cloud-based signing services** like [Azure Trusted Signing](https://learn.microsoft.com/en-us/azure/trusted-signing/) (~$9.99/month) or [SignPath.io](https://signpath.io/) — these remove the HSM-in-CI problem and let you sign from GitHub Actions without exporting private keys. **This is the path I'd recommend** if the price holds; it's the same trust level as an OV cert without the annual renewal pain.

### Packaging

- **Format:** Tauri supports MSI (via WiX) and NSIS. We ship **MSI** by default — cleaner for enterprise IT teams and supports per-machine + per-user installs. NSIS is a lighter alternative if MSI complexity becomes a blocker.
- **Icon:** `apps/desktop/src-tauri/icons/icon.ico` — real icon required before first release.
- **Installer copy:** name, publisher, version, and a short description go in `tauri.conf.json`. Windows installers show these in Add/Remove Programs.

### Auto-update

- **Same Tauri Updater plugin** as macOS. Manifest includes Windows targets:
  ```json
  "platforms": {
    "windows-x86_64": { "signature": "...", "url": "https://releases.nugget.rocks/0.2.0/Nugget_0.2.0_x64-setup.msi" }
  }
  ```
- **Signature:** same minisign key as macOS.
- **Check cadence:** same as macOS.
- Windows updater handles the MSI upgrade dance automatically via Tauri's updater logic.

### SmartScreen

- **First-release reputation is zero.** Users downloading an OV-signed unsigned-publisher build will see SmartScreen's "Windows protected your PC" dialog with an obscure "More info" link users don't always find. This is the main UX gotcha.
- **Reputation builds automatically** as downloads accumulate from the same publisher certificate. It typically takes a few hundred downloads over a few weeks.
- **Mitigations during ramp:**
  - Explicit download-page copy: "If you see a SmartScreen warning, click **More info** → **Run anyway**. This goes away as the app builds reputation."
  - Screenshots of the exact dialog with arrows pointing at the "More info" link.
  - A short video walkthrough of the first-run flow on the landing page.
- **If SmartScreen friction kills trials**, upgrade to EV certificate — instant trust, no reputation ramp.

### Windows costs

- Code-signing cert: **~$200–400/year** (OV) or **~$120/year** (Azure Trusted Signing) or **~$400–700/year** (EV)
- Everything else: free

---

## Marketing site

The landing page at **`https://nugget.rocks`** (and `https://www.nugget.rocks`) is a single static `index.html` plus an `assets/` folder, all under `site/` in this repo. It is the public-facing surface that explains what Nugget is and hosts the "Request beta access" form.

### Hosting

Served by **Cloudflare Pages** on the `nugget.rocks` zone, behind Cloudflare's CDN. Both the apex and `www` subdomain point at the same Pages project (custom domains in Workers & Pages → Pages → the site's project → Custom domains). The site has no build step — Pages serves `site/index.html` as-is.

DNS lives in the same Cloudflare zone as `releases.nugget.rocks` (R2) and `api.nugget.rocks` (Fly backend / Hono); the three subdomains are independent surfaces. The `howdy@` Email Routing worker described under [Per-tester onboarding playbook](#per-tester-onboarding-playbook) sits on the same zone too.

### Updating the site

Edit `site/index.html` (or anything under `site/assets/`) and push to whichever branch Pages is wired to — Pages auto-deploys on push. There's no separate workflow; the regular `git push` is the deploy. Verify with `curl -sI https://nugget.rocks` after a minute; the `cf-ray` header confirms it served from Cloudflare.

### Request-access form

The "Stake your claim" CTA opens a modal that POSTs to **`https://api.nugget.rocks/v1/beta-request`** (the Hono backend on Fly). The backend validates with Zod, applies a per-IP rate limit (5 requests/hour), and uses Resend to send an email **from `howdy@nugget.rocks`** to a hardcoded recipient list (`services/backend/src/lib/mailer.ts` → `BETA_REQUEST_RECIPIENTS`), with `Reply-To` set to the submitter so a reply lands in their inbox directly.

To add or remove a recipient, edit `BETA_REQUEST_RECIPIENTS` and redeploy the backend (see [BACKEND.md](BACKEND.md)). This is intentionally **not** env-driven — changing who receives prospective-tester mail is a reviewed code change.

For sending to work in production, the `nugget.rocks` domain must be verified in Resend (SPF + DKIM + DMARC). If sends fail with a 502 / "Resend error: ... not verified", that's the fix.

CORS on the backend allows exactly `https://nugget.rocks`, `https://www.nugget.rocks`, and the desktop `APP_BASE_URL` — anything else from a browser is rejected. The new endpoint is also covered by the global CORS allow-list in `services/backend/src/app.ts`.

---

## Build revocation

Two complementary mechanisms — both gated server-side, neither requires a desktop release to take effect.

### Per-user activation (current — beta-1+)

Each tester gets an email-bound activation code. The code is one-shot and is redeemed for an install_id + auth_token bound to that email. The auth_token lives in the OS keychain (macOS Keychain / Windows Credential Manager) and is sent on every proxy call as `Authorization: Bearer <token>`. Sharing the binary doesn't share access — copying the app data folder doesn't carry the keychain entry, so the recipient needs their own activation code.

Implemented across migrations `0005_install_gate.sql` (the original allowlist) and `0006_activation.sql` (codes + email + token columns). Workflow:

1. Tester emails `howdy@nugget.rocks` (or fills the request-access form on the marketing site) asking for an invite.
2. Admin opens `https://api.nugget.rocks/admin/invites-ui`, types the tester's email, hits "Create invite". A 24-character activation code appears.
3. Admin emails the code to the tester. (Resend integration deferred — emailed manually for now.)
4. Tester downloads the DMG/MSI from the link the admin sent, runs the app, types email + activation code on the activation gate.
5. Desktop calls `/v1/activate`; backend validates code, mints install_id + 32-byte auth_token, persists row in `install_allowlist` with `email` + `auth_token_hash`, marks code redeemed. Token + install_id stored in the OS keychain.
6. Every proxy and `/v1/deepgram/key` call from then on sends `X-Install-Id` + `Authorization: Bearer <token>`. Backend verifies the token resolves to that install_id and that `status='active'` AND `auth_token_revoked_at IS NULL`.

**Revoking a tester** flips `install_allowlist.status` → `revoked` (one click on `/admin/installs-ui` or `auth_token_revoked_at` is set). Next proxy call from that desktop returns 401 → desktop's activation gate reappears.

**Backwards compat:** rows created via the original `/admin/installs-ui` (no email, no token) keep working via the legacy X-Install-Id-only path. Once all dogfood installs have re-activated, you can clean up the legacy rows.

### Per-tester onboarding playbook

What you actually do, end-to-end, when a request lands. Time per tester: ~90 seconds once routing is set up.

#### Where the artifacts live (and how to find the latest version)

Built and signed by `.github/workflows/release.yml` on every `v*` tag. Each tag produces:

1. A **GitHub Release** at `https://github.com/jeanmw/discovery/releases/tag/v<version>` — same artifacts attached as downloadable assets.
2. The same artifacts uploaded to **Cloudflare R2** (bucket served via `releases.nugget.rocks`) at predictable, version-pinned URLs (see "Auto-update infrastructure" below for how the desktop derives them at update time).

**Critical:** the repo is private. GitHub Releases pages and `releases/latest` 404 for anyone who isn't a repo collaborator — i.e., for every tester. The only tester-facing distribution surface is **R2** at `releases.nugget.rocks`, which is a public Cloudflare bucket served via custom domain.

**Single source of truth for tester-facing URLs:** the [reply template](#reply-template-copy-paste) below in this file. We deliberately hardcode the current release's URLs into the template instead of pointing at a "latest" symlink, because (a) Cloudflare R2 doesn't natively support latest-symlinks the way GitHub does, and (b) keeping the version in plain text in this file makes it impossible to forget — git diff on every PR would show a stale version. **After tagging a new release, edit the template's URLs to the new version *in the same PR or a follow-up commit*.** The release checklist enforces this.

For internal verification (collaborators only):
- `gh release list --limit 5` — what's been published
- `curl -sI -o /dev/null -w "%{http_code}\n" https://releases.nugget.rocks/v<version>/Nugget_<version>_universal.dmg` — confirms the latest tag's macOS DMG is live in R2 before bumping `min_version` to it.

**Predictable per-release URLs** in R2:

| Platform | URL |
| --- | --- |
| macOS (universal) — installer | `https://releases.nugget.rocks/v<version>/Nugget_<version>_universal.dmg` |
| Windows x64 — installer | `https://releases.nugget.rocks/v<version>/Nugget_<version>_x64_en-US.msi` |

`<version>` is the `tauri.conf.json` / `package.json` version *without* the `v` prefix (e.g., `0.1.0-beta.7`, not `v0.1.0-beta.9`). The DMG file uses `Nugget` as the product name; the prefix matches the Tauri `productName`.

You **never email the binary** — DMG is ~100MB, well over Gmail's 25MB attachment limit and far beyond what testers want to wait on. Email a link to the R2 URL.

#### Receiving requests — `howdy@nugget.rocks`

Wired via Cloudflare Email Routing on the `nugget.rocks` zone. Mail is delivered into a fan-out **Email Worker** named `nugget-email-fanout` (Cloudflare → Workers & Pages) whose body is:

```js
export default {
  async email(message, env, ctx) {
    const targets = ["founder.personal@gmail.com", "cofounder.personal@gmail.com"];
    for (const addr of targets) {
      try { await message.forward(addr); }
      catch (e) { console.log(`forward to ${addr} failed: ${e.message}`); }
    }
  },
};
```

Both targets are registered as **verified destinations** in the Cloudflare Email Routing → Routes panel. Adding a teammate = verify their address as a destination, add their string to the array, redeploy the Worker. Removing = delete one line and redeploy. Routing logic stays on Cloudflare; nobody's personal Gmail forwarding settings hold load-bearing rules.

The `howdy@nugget.rocks` custom address points at the Worker (Routing Rules → `howdy@` row, Action: "Send to a Worker"). The catch-all is also pointed at the same Worker so typos (`info@`, `support@`, etc.) still reach both inboxes.

If a forward fails (e.g., a destination got removed), the Worker logs the failure but keeps going so other recipients still get the message. Failures show up in Workers & Pages → `nugget-email-fanout` → **Logs**, and individual delivery attempts appear in Email Routing → **Activity Log**.

#### Per-request workflow

When a request lands in your inbox:

1. Open `https://api.nugget.rocks/admin/invites-ui`.
2. Form: paste the tester's email + an optional note (where they came from, what they're working on). Click **Create invite**. Copy the 24-char code from the table — formatted with dashes already (`XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`).
3. Reply to the tester with download URL + code (template below). Code is single-use, expires in 14 days, and is bound to the email you typed in step 2.
4. Tester runs the installer → "Stake your claim" gate → pastes their email + the code → backend mints an install_id + 32-byte auth token → token lands in their OS keychain (macOS Keychain / Windows Credential Manager).
5. Optional: drop a one-line "what made you want to try this?" question. Pre-PMF qualitative replies are gold.

#### Reply template (copy-paste)

> ⚠️ **Update this template's version on every release.** The URLs below are hardcoded to the current release. The release checklist (later in this file) requires you to bump them when you tag a new version. Sending a tester a stale link is silently broken — they'll just get a 404 with no clue why.
>
> **Current release: `v0.1.0-beta.9`.** If you're reading this and `gh release list --limit 1` shows something newer, this template is stale — fix it before sending the email.

```
Hey <name>,

Thanks for asking — sending you Nugget below.

Mac (universal — Apple Silicon + Intel):
https://releases.nugget.rocks/v0.1.0-beta.9/Nugget_0.1.0-beta.9_universal.dmg

Windows (x64):
https://releases.nugget.rocks/v0.1.0-beta.9/Nugget_0.1.0-beta.9_x64_en-US.msi

Activation code: XXXX-XXXX-XXXX-XXXX-XXXX-XXXX

Open the app, paste the code on the "Stake your claim" screen along with this email
(<their-email>), and you're in. The code is single-use and expires in 14 days, so
activate within that window. If anything's broken or feels off, just reply to this
thread — I'll see it directly.

— Jean
```

If a tester reports "404, can't download": you almost certainly forgot to update the version in this template after the most recent release. Confirm the live version with `gh release list --limit 1`, fix the template URLs, and re-send. Don't tell the tester to "go to GitHub Releases" — the repo is private and that link 404s for them.

#### Common follow-ups

- **They didn't get the activation email** — there is no activation email. The code goes in *your* reply. We don't auto-send (Resend integration deferred); the admin manually copy-pastes from the invites table.
- **Code expired before they used it** — mint a new one at `/admin/invites-ui` for the same email; reply with just the new code.
- **They want to install on a second machine** — each install_id is one machine. Issue a second invite for the same email (the activation flow allows multiple active installs per email).
- **They want to share with a colleague** — issue an invite for the colleague's email; do not give the same code to two people. Codes are single-use anyway.
- **Their machine got wiped** — issue a new invite. The old install_id row in `install_allowlist` is now orphaned but harmless; the proxy 401's any request from a wiped keychain so the original token can't come back.
- **They report it's broken** — admin metrics page at `https://api.nugget.rocks/admin/metrics` shows their install's recent events (look up by install_id from `/admin/installs-ui`). Provider error codes + counts surface there. No transcript / audit / nudge content is sent up.

### Minimum-version floor (kill-switch)

The desktop sends `X-Nugget-Version` on every proxy call. The backend checks against `min_version` (single-row table). Any build below the floor gets `426 Upgrade Required`. The desktop polls `/v1/version/min` on launch (5-min TTL) and surfaces the `UpdateBanner` proactively, so users see "please update" before they hit a 426 mid-call. The banner's "Download update" button calls `tauri-plugin-shell`'s `open()` on the platform-appropriate public R2 URL — see "Auto-update infrastructure" below for the URL construction.

Set the floor at `https://releases.<domain>/admin/version-ui` only **after** the new release is in R2 — otherwise users get stuck on "please update" with nothing to update to.

### HMAC envelope (optional, recommended for public beta and beyond)

Every proxy call carries `X-Nugget-Sig: hex(HMAC_SHA256(install_id || "." || ts, BAKED_SECRET))` and `X-Nugget-Ts`. The shared secret is baked into release builds at compile time via `NUGGET_PROXY_SECRET`; the matching value lives on the backend as a `fly secret`. The backend verifies the signature within ±5 min of server clock; mismatched signature → `401 invalid_signature`.

The envelope blocks non-Discovery clients from hitting the proxy as a free LLM gateway even if the URL leaks. Skipping it is fine during dogfood (leave the secret unset on both sides) and turning it on later is a coordinated change: bake the secret into the next release, deploy the backend with `NUGGET_PROXY_SECRET` set, then bump `min_version` to that release.

### Cross-compiling Windows from a Mac

Officially unsupported by Tauri. **You don't need to.** GitHub Actions' `windows-2022` runner builds the MSI for you on every tag. Local Mac → push tag → CI does the Windows build. If you want to QA Windows locally, UTM with a Windows 11 ARM ISO is free; otherwise wait for the artifact in the GitHub Release.

---

## Auto-update infrastructure

**Browser-redirect model, not in-place auto-install.** When the backend's `min_version` rises above a running build:

1. The desktop's poll of `/v1/version/min` (or the next `/v1/proxy/*` call returning 426) flips `update_required = true` in `get_update_status`.
2. `apps/desktop/src/components/UpdateBanner.tsx` shows the orange "Update required" strip.
3. The user clicks "Download update". The button calls `tauri-plugin-shell`'s `open()` on a URL constructed from `min_version` + the running platform — opens the DMG / MSI in the user's default browser.
4. They download, drag-to-Applications (mac) or run the MSI (windows), relaunch.

**No `latest.json`. No minisign verification on the desktop side.** Binary integrity is provided by Apple Developer ID (DMG) and Azure Trusted Signing (MSI), which the OS verifies at install time.

URL pattern (stable since beta.1, baked into the `Upload to Cloudflare R2` step's `destination-dir: ${{ github.ref_name }}`):

| Platform | URL |
|---|---|
| macOS (universal) | `https://releases.nugget.rocks/v<version>/Nugget_<version>_universal.dmg` |
| Windows (x64) | `https://releases.nugget.rocks/v<version>/Nugget_<version>_x64_en-US.msi` |

The desktop derives this URL via `downloadUrlForVersion()` in `UpdateBanner.tsx` from the `min_required` value the backend reports — single source of truth, no separate "latest" variable to drift, no admin step to remember.

**Why not Tauri's auto-updater plugin?** We used to ship `tauri-plugin-updater` with a dynamic-endpoint pattern (`https://releases.nugget.rocks/updater/{{target}}/{{arch}}/{{current_version}}`), which needs a server-side handler R2 doesn't have. `tauri-action`'s static `latest.json` emission was also unreliable in CI — it consistently logged `Signature not found for the updater JSON. Skipping upload...` for both macOS and Windows builds even with all signing secrets correctly set, so no manifest ever made it to R2. Browser-redirect sidesteps the whole stack.

**Rollback:** push a release tag for the prior good version (or just keep the prior tag's R2 dir intact — they're immutable). Drop `min_version` back to that prior version. Users on the broken build get the banner pointing at the prior URL.

### TODO — restore in-place auto-update with minisign signature verification (deferred)

**Status:** browser-redirect is the deliberate stop-gap. Re-introduce the Tauri updater (or our own equivalent) when distribution scales beyond hand-managed beta.

**Why we deferred it:** see "Why not Tauri's auto-updater plugin?" above. `tauri-action`'s `latest.json` emission was failing on every release (signature path-resolution heuristic mismatch on universal-darwin + Windows MSI), and switching to a self-rolled updater pipeline is ~60–90 min of careful work that didn't make sense for pre-PMF beta.

**Why it's safe to defer for now:** every layer of the threat model except minisign-on-update is already covered.

| Concern | Covered by |
|---|---|
| Random person finds the public download URL and installs the app | Per-install activation: `/v1/activate` requires `install_id` to be in `install_allowlist` (admin-managed), proxy returns 403 for unactivated installs. Sharing the URL gives someone a paperweight. See `apps/desktop/src-tauri/src/store/auth_token.rs` for the keychain binding. |
| Tampered binary at install time | Apple Developer ID (DMG) + Azure Trusted Signing (MSI). Gatekeeper / SmartScreen reject altered binaries before launch. |
| CDN swap of an Apple-signed binary that *also* has a valid Apple cert | **NOT covered.** This is the layer minisign-on-update would have added. Realistic only against an attacker who has compromised both R2 *and* an Apple Developer cert; far down the stack from any plausible attack on a beta product. |
| Auth-token stolen from one machine | Keychain ACLs scope reads to the signed binary; copying the app data folder doesn't carry keychain access. Server-side revocation flips `auth_token_revoked_at` and kills future calls. |

**When to revisit:**

- Distribution audience grows past ~50 users (manual reinstall on every release stops scaling).
- We add a "force-update for security" use case (e.g. backend secret rotation that needs every install on the new build within hours, not days).
- We start signing artifacts with a cert that isn't from a major OS-trusted CA (then OS-level signature verification matters less; minisign matters more).

**Rough plan for re-introduction:**

1. Bypass `tauri-action`'s GH-release upload step. Have each platform job export the bundle directory as a GitHub Actions artifact (cross-job).
2. New "compose-and-publish" job downloads both, reads `.sig` files from disk, writes a valid `latest.json` from a template, uploads everything to R2 + creates the GH Release.
3. Re-add `tauri-plugin-updater` to Cargo.toml + lib.rs registration with endpoint set to the static `https://releases.nugget.rocks/updater/latest.json` (NOT the placeholder pattern — that's what was broken).
4. Re-add the `pubkey` (minisign public key) to `tauri.conf.json`'s `plugins.updater` block. The matching private key (`TAURI_SIGNING_PRIVATE_KEY` + password) is already a configured GitHub secret.
5. Keep the browser-redirect path as a fallback for when the updater plugin can't fetch the manifest (e.g. partial outage of R2's CDN edge).

---

## Release pipeline (GitHub Actions)

One workflow, two platform jobs, triggered on `v*` tags.

```
.github/workflows/release.yml
├── build-macos (runs-on: macos-14)
│   ├── checkout, install Node + Rust + pnpm
│   ├── pnpm install
│   ├── tauri build (with APPLE_* secrets for signing + notarization)
│   ├── upload .dmg as artifact
│   └── post-build: staple + verify with spctl
├── build-windows (runs-on: windows-2022)
│   ├── checkout, install Node + Rust + pnpm
│   ├── pnpm install
│   ├── tauri build (with signing key from Azure Trusted Signing)
│   ├── upload .msi as artifact
│   └── post-build: verify with signtool
└── publish (runs-on: ubuntu-latest, needs: [build-macos, build-windows])
    ├── download release assets (DMG + MSI) from the draft GH Release
    ├── upload them to R2 under /v<tag>/
    └── promote the draft GH Release to published
```

Secrets needed:

| Secret | Used by |
|---|---|
| `APPLE_ID` | macOS notarization |
| `APPLE_TEAM_ID` | macOS signing |
| `APPLE_APP_SPECIFIC_PASSWORD` | macOS notarization |
| `APPLE_SIGNING_IDENTITY` | macOS codesign |
| `APPLE_CERTIFICATE` / `APPLE_CERTIFICATE_PASSWORD` | macOS cert import to keychain |
| `WINDOWS_SIGNING_KEY` or `AZURE_TRUSTED_SIGNING_*` | Windows codesign |
| `TAURI_SIGNING_PRIVATE_KEY` | Tauri updater minisign |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | minisign key passphrase |
| `R2_ACCESS_KEY_ID` / `R2_SECRET_ACCESS_KEY` | artifact upload |
| `CLOUDFLARE_API_TOKEN` | CDN cache purge |

---

## Release checklist

Before tagging a release, confirm:

- [ ] `pnpm lint && pnpm typecheck && pnpm test && cargo test -p nugget` all pass on main
- [ ] Smoke-run a file-replay session end-to-end and spot-check the coach, guidance, and audit outputs against a known-good transcript (no automated eval harness today)
- [ ] Manual QA on macOS: full call end-to-end, stealth check (pill not in screen share), transcription check, audit generation, share flow
- [ ] Manual QA on Windows: same as macOS
- [ ] Version bumped in `apps/desktop/src-tauri/tauri.conf.json` and `apps/desktop/package.json`
- [ ] Release notes written (short: what's new, what's fixed, anything users need to know)
- [ ] `CLAUDE.md` reflects any new commands, conventions, or gotchas from this release
- [ ] Tag pushed: `git tag v0.2.0 && git push origin v0.2.0`
- [ ] CI run green
- [ ] Updater manifest updated and CDN purged
- [ ] Smoke test: install the fresh build from the download page on a clean VM/machine, run through first-run, start a session
- [ ] **Update the [reply template](#reply-template-copy-paste) in this file** with the new version (Mac DMG URL + Windows MSI URL + the "Current release" callout). The template is what we paste into tester emails; a stale version = silent 404 for every new tester. Easiest: search this file for the previous version string and replace-all with the new one.

---

## Rollout plan

We don't go from zero to "public download page" in one step.

### Phase 1 — Dogfood (now)

- Two people (you + your colleague), BYO API keys, unsigned local dev builds.
- Goal: catch the obvious bugs, validate the Mom Test prompts against real calls, iterate on the floating pill UX.
- Ends when: both dogfooders run 10+ real discovery calls through the tool without a crash and the Methodology Audit produces outputs you'd actually share with someone.

### Phase 2 — Private beta (~5–15 users)

- Signed, notarized/reputation-building builds distributed via a hidden download link shared in DMs (not the public site).
- Small feedback loop, fast iteration, no commercial tier yet — all BYO keys.
- Goal: validate the product with founders who don't know us personally. Catch the bugs that only show up when you're NOT the one who built it.
- Ends when: retention over 2 weeks is >50% (meaning people use it more than once) and qualitative feedback points at a clear core value.

### Phase 3 — Public beta (~50–200 users)

- Public download page, signed builds, auto-update wired up.
- Optional managed tier available (Stripe + backend key proxy).
- Goal: stress-test infrastructure, build SmartScreen reputation on Windows, gather COGS data from real usage.
- Ends when: infra is stable, commercial conversion pattern is visible, and we're ready to call it GA.

### Phase 4 — GA

- Landing page polish, pricing page, the whole commercial surface.
- SOC 2 Type I prep starts (not ships) if an enterprise prospect is asking.
- Everything we deferred from v1 — public share links, team dashboards, CRM integrations — becomes fair game for v2 scoping.

---

## Costs summary

| Item | One-time | Annual | Notes |
|---|---|---|---|
| Apple Developer Program | — | $99 | Required for macOS signing + notarization |
| Windows code-signing (Azure Trusted Signing) | — | ~$120 | Cloud-based, no HSM hassle |
| Cloudflare R2 storage | — | ~$0–10 | At small scale, effectively free |
| Domain + DNS | ~$10 | ~$10 | nugget.rocks or similar |
| GitHub Actions minutes | — | $0 | Free tier covers this easily |
| **Total** | **~$10** | **~$240** | Before the first commercial dollar |

If we upgrade to an EV cert for Windows later, add ~$400–500/year.

---

## Open questions

- **Domain:** `nugget.rocks` is registered. The updater endpoint and binary host point at `releases.nugget.rocks`. The bundle identifier is `com.nugget.app` (kept short rather than `rocks.nugget.app` reverse-DNS — bundle IDs don't have to mirror the marketing domain, and the migration code knows about this exact value).
- **Windows certificate provider:** Azure Trusted Signing vs SSL.com OV cert vs SignPath. Decide before the first Windows build.
- **Updater host:** Cloudflare R2 (recommended — zero egress fees) vs S3 + CloudFront vs our own VPS. R2 is the right answer at our scale.
- **Release cadence:** weekly, biweekly, or on-demand? Recommendation: on-demand during dogfood, biweekly during private beta, weekly once auto-update is proven.

Decide these before the private beta starts, not before the first dogfood build.
