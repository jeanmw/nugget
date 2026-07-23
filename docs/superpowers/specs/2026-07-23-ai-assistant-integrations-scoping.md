# Claude / OpenAI integrations — scoping (2026-07-23)

**Status:** scoping only — nothing here is committed to. Written to answer: "should Nugget let users
access their call data from Claude and ChatGPT, the way Granola does — and can we do it without
giving up the local-first privacy posture?"

**TL;DR recommendation:** phase it. Ship a **local MCP server** first (data never leaves the
device, no legal change, ~small effort, real differentiation — no competitor offers an official
local-first path). Follow with an **explicit-share remote MCP** (per-session opt-in upload → reach
claude.ai web + ChatGPT) using the share-artifact pipeline that's already designed but dormant.
Treat Granola-style **full cloud sync** as a deliberate, separate decision — it collides with the
"Cloud sync of raw transcripts" non-goal, the thin-backend rule, and explicit privacy-policy
promises, and should only happen if dogfood/beta demand proves the local + explicit-share tiers
insufficient.

---

## 1. What "Granola integration with Claude / OpenAI" actually is

Granola ships **Granola MCP**: a **remote (cloud-hosted) MCP server** at `https://mcp.granola.ai/mcp`
that users add to Claude (Settings → Connectors → custom connector) or ChatGPT (Developer Mode /
apps) with a browser OAuth flow. It works because Granola's product is cloud-synced — the server
reads notes/transcripts Granola already stores server-side.

Tool surface (verified against the live connector):

| Tool | What it does |
|---|---|
| `get_account_info` | email + active workspace |
| `list_meetings(time_range, folder_id?)` | titles + metadata |
| `list_meeting_folders()` | folder index |
| `get_meetings(ids, max 10)` | notes, AI summary, attendees |
| `get_meeting_transcript(id)` | verbatim transcript (paid plans only) |
| `query_granola_meetings(query)` | **server-side RAG over all meetings, answer with citations** |

Design notes worth stealing:
- The `query_*` tool is the smart part: retrieval + synthesis happens server-side, so the assistant
  doesn't page through raw transcripts (token cost, context limits) — it gets a cited answer.
- Plan gating: free tier = 30 days of meetings, no transcript tool. Transcripts are the paid unlock.
- Enterprise: MCP is **disabled by default**, admin opt-in per workspace.

The rest of the category (Fireflies — first meeting tool in Claude's Connectors Directory, Fathom,
Otter, Read AI, Fellow) all follow the same pattern: **remote MCP + OAuth + cloud-stored
transcripts, directory-listed**. Nobody ships an official local-first integration. (Multiple
*community* projects scrape Granola's local cache file into a stdio MCP server — evidence users
want local access badly enough to build it themselves.)

### Platform reality check (mid-2026)

| Surface | Local MCP (stdio / localhost) | Remote MCP (HTTPS + OAuth) |
|---|---|---|
| Claude Desktop | ✅ stdio config + one-click `.mcpb` desktop extensions | ✅ |
| Claude Code | ✅ stdio / localhost streamable-HTTP | ✅ |
| claude.ai web / mobile | ❌ | ✅ (custom connectors on all plans, incl. Free) |
| ChatGPT web / mobile | ❌ | ✅ (Developer Mode, paid plans) |
| ChatGPT desktop | ⚠️ partial — shares Codex CLI MCP config, single-sourced, verify | ✅ |
| Cursor / other IDE clients | ✅ | ✅ |

Remote MCP auth requirements: OAuth 2.1 + PKCE; Claude callback
`https://claude.ai/api/mcp/auth_callback`; both Anthropic and OpenAI now prefer **CIMD** (Client ID
Metadata Documents) over Dynamic Client Registration for client registration. ChatGPT's Deep
Research additionally requires an exact `search` + `fetch` two-tool read-only contract if we ever
want that surface.

So the fork in the road is structural, not implementation detail: **local-only reaches Claude
Desktop/Code and IDEs; the browser assistants (claude.ai, ChatGPT web) are unreachable without a
server holding the data.**

---

## 2. Where Nugget stands today (audit of the relevant plumbing)

Findings from a pass over the codebase, 2026-07-23:

1. **The cloud-share pipeline is dormant scaffold.** The backend half is fully built
   (`services/backend/src/routes/artifacts.ts` + `artifact.service.ts`: workspace-scoped artifacts,
   libsodium-sealed under `ARTIFACT_ENCRYPTION_KEY`, soft-delete/revoke) — but the desktop half is
   six `unimplemented!()` stubs in `apps/desktop/src-tauri/src/share/mod.rs`, and `share_session`
   in `commands.rs` returns "sharing is not implemented yet". Nothing on the desktop ever calls the
   artifact routes. (DECISIONS.md 2026-04-20: cloud share deliberately deferred.)
2. **Two disjoint identity models.** Desktop = per-**install** (anonymous UUID + activation bearer
   token). Backend web-share = per-**user** (magic-link → JWT → workspace), with zero desktop
   wiring. A remote MCP server serving "my calls" from a browser needs the per-user model — that's
   the central identity gap for any remote option.
3. **Field-level DB encryption is not actually wired.** `store/crypto.rs` (AES-GCM + keychain key)
   exists but has **zero callers**; transcript/nudge/audit bodies are plaintext on disk
   (`store/mod.rs` TODO says so — plaintext fine for dogfooding). Any integration that raises the
   value of the local DB should land after (or alongside) closing this.
4. **The Google Calendar OAuth stack is the template** for backend-mediated integrations
   (`routes/integrations_google.ts`, state-JWT, unauthenticated callback mounted before install
   auth, dedicated encryption key, proxy-through-never-store reads) — but it's keyed by
   `install_id`, not a user account.
5. **The in-app Ask surface (`coach/ask.rs`) already does single-session Q&A** with product-tuned
   grounding prompts. An external-assistant integration is the cross-session, user's-own-assistant
   generalization of Ask — complement, not replacement (Ask keeps working mid-call and for users
   who never touch Claude/ChatGPT).
6. **The privacy policy makes load-bearing promises** (`apps/desktop/src/lib/legal.ts`, PP §1–3,
   TOS §7–8): session data is "**stored locally on your device**"; AI-request content "merely
   transits our infrastructure without being retained"; server-side storage is explicitly
   enumerated (metrics, custom modes, personas, Google refresh token). Retaining transcripts
   server-side contradicts these and requires a PP/TOS version bump → **re-prompts every user**.
7. **CLAUDE.md non-goals** list "Cloud sync of raw transcripts", and DECISIONS.md's thin-backend
   entry rules out holding "any content that didn't come through an explicit 'share' action." The
   explicit-share action is the sanctioned door.
8. No MCP, webhook, or programmatic/JSON export exists anywhere. Export is local md/txt/pdf. The
   natural data seam for an MCP server already exists as Rust functions: `get_session_with_data`,
   `list_sessions`, the export renderers, and the audit rows.

---

## 3. Options

### Option A — Local MCP server in the desktop app (local-first)

A read-only MCP server embedded in (or side-car to) the Tauri Rust backend, exposing the local
SQLite store. Two transports from one implementation:

- **stdio sidecar binary** + a **`.mcpb` desktop extension** → one-click install into Claude
  Desktop (no JSON editing), also works for Claude Code and Cursor.
- Optionally a **localhost streamable-HTTP endpoint** (Obsidian's pattern:
  `127.0.0.1:<port>/mcp`, token auth) → covers Claude Code natively and possibly ChatGPT desktop
  via its Codex-shared MCP config.

Proposed tool surface (Granola parity + Nugget's actual differentiator, the coaching layer):

| Tool | Backed by |
|---|---|
| `list_sessions(time_range, mode?)` | `store::list_sessions` |
| `get_session(id)` — metadata, score, mode | `list_sessions` row |
| `get_transcript(id)` — speaker-labeled, remote-numbered | `store::list_utterances` / export renderer |
| `get_coaching_report(id)` — latest audit, wins/misses/ask-next-time | `audits` latest-by-created_at (respect `isAuditStale` semantics) |
| `get_nudges(id)` | `nudges` |
| `search_sessions(query)` | new — SQLite FTS5 over utterances/audits (no LLM needed for v1) |

Deliberately read-only (Claude's directory guidance: `readOnlyHint` annotations, read/write split —
we'd be all-read).

**Pros:** transcripts never leave the device — zero change to legal.ts, fully consistent with
every current promise and the non-goals list; no backend work, no identity work, no OAuth; small
surface (mostly serializing existing store reads over MCP); **differentiation** — the entire
category is cloud-only, so "your calls stay on your machine *and* your AI assistant can read them"
is a positioning line nobody else can say, and it compounds with Nugget's stealth-recording pitch;
shippable in dogfood quickly.

**Cons / risks:** no claude.ai web, no ChatGPT web/mobile — desktop-assistant users only; any MCP
client the user connects gets **all** sessions (mitigate: settings toggle default-off, per-mode or
per-session exclusions later); raises the value of a currently-plaintext DB (wire
`store/crypto.rs` first); `.mcpb` packaging + a settings UI + docs are the real cost, not the
server.

**Rough size:** ~1–2 weeks. MCP server over existing store reads is days; FTS, `.mcpb` packaging,
settings gate, consent copy, telemetry events are the rest.

### Option B — Explicit-share remote MCP (opt-in per-session cloud)

Finish the dormant share pipeline: user explicitly shares a session ("Share to my AI assistant" /
share-to-workspace), desktop uploads a `transcript_with_report` artifact (encrypted at rest
server-side, revocable), and a **remote MCP server on the Hono backend**
(`api.nugget.rocks/mcp`) exposes *only shared artifacts* to the authenticated user.

Required pieces:
1. Desktop share client — implement the `share/mod.rs` stubs (magic-link exchange, upload, revoke)
   + a `transcript_with_report` artifact kind.
2. Per-user identity on desktop — magic-link → JWT wiring (backend already has users/sessions/
   workspaces); link install ↔ user account.
3. MCP endpoint on Hono with OAuth 2.1 + PKCE, CIMD registration, Claude/ChatGPT callback
   allowlisting. (The Google OAuth code is the in-house template for the token handling, but this
   is us *being* the OAuth provider, not a client — new surface.)
4. Legal: modest PP/TOS amendment — extend the server-side-storage enumeration to "call artifacts
   you explicitly share", which is arguably already within the "shared only when you choose"
   framing but must be made explicit. Version bump → all-user re-prompt (bundle with another legal
   change if one is pending).

**Pros:** reaches claude.ai web + ChatGPT web/mobile; stays inside the thin-backend rule (only
explicit-share content stored); revocation story already built (artifact revoke → 410); natural
path to the Connectors Directory listing later (requires remote server, privacy policy URL, tool
annotations); the per-user identity work is needed anyway for Granola-style teammate sharing, which
is already on the product roadmap ("Granola-style sharing with teammates").

**Cons / risks:** the UX is "share each call you want queryable" — real friction vs. Granola's
everything-just-there; meaningful backend + auth work (being an OAuth provider is the hard part);
server now holds call content (encrypted, but subpoena/breach surface exists — the thing the
thin-backend decision was avoiding); key separation question: shared-call content should get its
own encryption key, not ride `ARTIFACT_ENCRYPTION_KEY` which also encrypts provider keys.

**Rough size:** ~4–6 weeks (share client + account linking + OAuth-provider MCP + legal + admin
controls).

### Option C — Full opt-in cloud sync + remote MCP (Granola parity)

Background-sync all sessions to the backend; remote MCP over the whole corpus, plus a
`query_nugget_calls` server-side RAG tool (which could route through the existing model proxy).

**Pros:** best assistant UX (everything queryable, no per-call ceremony); enables the roadmap-adjacent
team features (dashboards are a non-goal *today*, but this is the substrate they'd want); RAG
answer tool ≫ raw transcript paging for cross-call questions ("what do prospects keep saying about
pricing?" — genuinely the killer query for a discovery tool, and un-servable by per-session tools).

**Cons:** directly reverses the "Cloud sync of raw transcripts" non-goal and the thin-backend
"does NOT store unshared transcripts" rule; material PP/TOS re-paper (the "stored locally" claims
are pervasive) + all-user re-prompt; compliance surface balloons exactly as the DECISIONS.md entry
predicted (retention policy, deletion guarantees, DPA posture with our own subprocessors, eventual
SOC2 pressure once teams are involved); undermines the stealth+private positioning that
differentiates us from the cohort. Pre-PMF, this is a strategy change, not a feature.

**Rough size:** 2–3 months properly (sync protocol, conflict/resume semantics, server-side
encryption + key mgmt, RAG pipeline, legal, admin/enterprise controls).

### Non-MCP alternatives considered (cheap, partial)

- **Better export**: add `session.json` / markdown-bundle export users can drag into any assistant.
  Near-zero cost, no persistent integration; worth doing regardless (the JSON export was cut from
  scope once before, DECISIONS.md).
- **In-app "Ask" expansion to cross-session**: keeps everything local and in-product, no MCP — but
  it's our chat UI, not the user's assistant of choice, and doesn't answer the actual request.

---

## 4. Storage cost & backend substrate

### Raw storage is a rounding error — size the right cost

Call content is text, not audio (raw audio is never persisted, and that wouldn't change). A 1-hour
call at ~150 wpm is ~9k words ≈ 50–60 KB of text; stored as utterance rows with timestamps,
speaker labels, and JSON metadata plus the audit report, budget **~250 KB per call-hour**
(encryption overhead negligible).

| Scale | Content volume | R2 ($0.015/GB/mo) | Fly volume ($0.15/GB/mo) |
|---|---|---|---|
| Dogfood/beta: 50 users × 15 calls/mo | ~190 MB/mo, ~2.3 GB/yr | pennies | pennies |
| 1,000 users × 20 calls/mo | ~5 GB/mo, ~60 GB/yr | ~$1/mo | ~$9/mo |
| 10,000 users × 20 calls/mo | ~50 GB/mo, ~600 GB/yr | ~$9/mo | ~$90/mo |

(R2 has zero egress fees and we already run an R2 account for releases.) So **storage $ never
decides between these options**. The costs that actually scale with the decision are:

1. **Datastore/ops posture** — see below; this is the real "migration" question.
2. **Durability obligation** — the moment we hold call content users can't regenerate, backup/DR
   stops being optional. Today a dead volume loses custom modes and tokens (annoying,
   recoverable); with transcripts it's a user-facing catastrophe. This is an engineering-time and
   on-call cost, not a $/GB cost.
3. **RAG/query COGS** (Option C's `query_my_calls`) — embeddings are trivial (~12–15k tokens per
   call-hour; fractions of a cent per call at current embedding pricing), but every answer is an
   LLM completion. Same COGS discipline as the live surfaces applies (server-side model choice via
   the existing model-surface mechanism, prompt caching, capped retrieval context).

### Does the backend need to migrate?

Current substrate: **one Fly machine (shared 2-CPU / 1 GB), better-sqlite3 on a single mounted
volume, `auto_stop_machines` on, no streaming backup** — a deliberately thin, stateless-ish proxy
that happens to have a small SQLite file. `fly.toml` already flags the constraint ("once we move
off single-volume SQLite to multiple machines").

- **Option A: no backend involvement at all.** Zero migration, zero new infra cost.
- **Option B: current stack survives — hardened, not replaced.** Shared artifacts are discrete
  sealed blobs; SQLite handles that fine at beta scale. Two cheap hardening moves when call
  content lands: (1) put artifact **ciphertext in R2**, keep only metadata rows in SQLite (keeps
  the DB tiny, R2 cost ~nothing); (2) add **streaming backup** (e.g. Litestream → R2, ~$0) because
  of the durability obligation above. Days of work, **~$5–20/mo** infra. No re-platform. Also do
  the key separation then: shared-call content under its own encryption key, not
  `ARTIFACT_ENCRYPTION_KEY` (which also encrypts provider keys).
- **Option C: this is where a real migration lives.** Full sync means per-user corpora,
  continuous write load from sync, concurrent read load from MCP + RAG, FTS/vector indexes, and
  HA expectations (holding user data on one auto-stopping machine in one region is not a posture
  you can defend). better-sqlite3 is also *synchronous* — big corpus queries block the Node event
  loop, which the proxy traffic shares. Realistic target: **managed Postgres (+pgvector) + R2 for
  blobs + multi-machine Fly**, with a table migration and cutover for the existing data.
  ~$50–150/mo infra at 1k-user scale — cheap — but the migration engineering, backup/DR, retention
  tooling, and on-call burden are folded into (and dominate) Option C's 2–3 month estimate. This
  is precisely the "thin backend so we don't run a data service" decision (DECISIONS.md) being
  reversed — the infra bill is fine; the operational identity change is the cost.

One more asymmetry worth naming: **Option A shifts storage cost to zero forever** (the user's disk
holds the corpus), while B/C put us on a slope where storage, backup, and query COGS all scale
with usage. Pre-PMF, A's cost curve is flat at $0; that's not the deciding factor, but it
compounds with its privacy story.

---

## 5. Review & distribution gates

The headline: **no option requires third-party review to ship.** Both platforms let users attach a
custom MCP server themselves — review only enters the picture for *directory/store listing*, i.e.
discoverability. So review is never on the critical path; it's an optional, later track.

**To ship (no review, any option):**
- **Claude — paste-URL custom connector** (remote, Options B/C): user adds the server URL in
  Settings → Connectors. No Anthropic approval. One caveat: on Team/Enterprise plans an org
  *owner* must add custom connectors — real friction for B2B users, and the mirror image of
  Granola's enterprise "MCP off by default" posture.
- **Claude Desktop / Claude Code — local** (Option A): stdio config entry or a sideloaded `.mcpb`
  desktop extension. No review. The sidecar binary rides our existing Developer ID signing +
  notarization pipeline (notarization is an automated malware scan we already pass, not a human
  review) — minor CI work, no new gate. We distribute outside the Mac App Store, so no Apple
  review applies to any of this.
- **ChatGPT — Developer Mode connector** (remote only): user enables Developer Mode (paid plans)
  and adds the URL. No OpenAI review. Enterprise workspaces are admin-controlled.

**For discoverability (optional review, post-beta at the earliest):**
- **Anthropic Connectors Directory** (where Fireflies, Fathom, Otter, Read AI are listed): human
  review against published requirements — production-ready remote server (or `.mcpb` for the
  Desktop-extension category), `title` + `readOnlyHint`/`destructiveHint` annotations on every
  tool, read/write split (we'd be all-read — the easy case), privacy policy URL, test credentials
  + support contact, directory-policy compliance. Our specific wrinkles:
  1. **Invite-gated activation** — reviewers need working test accounts; realistically this whole
     track waits until we're out of invite-only beta.
  2. **The privacy policy is part of the review artifact** — it must accurately describe whatever
     storage model we ship, so the legal work in Options B/C precedes listing, not just launch.
  3. **Stealth-recording positioning** could draw consent-policy scrutiny. Mitigation to present:
     the consent-script onboarding step and disclosure-first framing. The entire meeting-recorder
     cohort passed review, so recording tools per se are accepted; lead with consent, not stealth,
     in the submission.
- **OpenAI**: there is no listing path for plain data connectors short of building a ChatGPT App
  (Apps SDK — UI components + a heavier app-store-style review). Not worth it for read-only data
  access; skip, and rely on Developer Mode paste-URL.

**Net effect on the options:** review adds ~zero implementation complexity to shipping any of
A/B/C. It adds a later, parallel track (directory submission) whose difficulty is roughly equal
for B and C — except that C's privacy policy and data-handling story gets more scrutiny because
there's more to scrutinize. Option A can pursue the Desktop-extension directory category with the
least paperwork of all (no server, no OAuth review surface, read-only tools).

---

## 6. User-experience difficulty

Setup friction and *recurring* friction are different axes, and the options split on them.

### Option A — local MCP: easy one-time setup, invisible afterwards, but reach-limited

- **Setup (once per machine):** with a `.mcpb` desktop extension the flow is: Nugget Settings →
  enable "Connect AI assistants" (consent copy) → "Install into Claude Desktop" button → Claude
  Desktop shows an install prompt → done. ~2 minutes, no JSON, no account, no OAuth. Claude Code /
  Cursor users get a copyable `claude mcp add` one-liner instead — fine for that (technical)
  audience.
- **Ongoing:** essentially zero — user just asks Claude about their calls. First tool use shows
  Claude's standard permission prompt (mild, expected).
- **Friction that doesn't go away:** desktop-only (nothing on phone or claude.ai web); per-machine
  setup (two laptops = two installs); **most ChatGPT users get nothing** — that's the audience
  cost, and it's a hard edge, not a rough one.
- **Design wrinkle to settle at build time:** once field-level DB encryption is wired, a
  standalone stdio sidecar reading the SQLite file needs its own access to the keychain master key
  (keychain ACL prompt risk — see the signing-identity gotchas). The alternative — sidecar proxies
  to the running Nugget app over localhost — avoids the keychain issue but means "Nugget must be
  running" becomes a user-visible failure mode ("why can't Claude see my calls?" → app wasn't
  open). Pick one and write the error message for the other case.

### Option B — explicit-share remote: medium setup, the worst *recurring* UX

- **Setup (once):** create a Nugget account (magic-link email — net-new concept for users who've
  never needed an account) → connect the assistant. Claude side is paste-URL + OAuth: clunky but
  one-time, and directory listing later makes it one-click. **ChatGPT side is genuinely awkward
  for non-technical users**: find Settings → enable Developer Mode (a beta toggle on paid plans)
  → add app by URL → OAuth. For a founder audience this is a support-ticket generator.
- **Ongoing — this is the problem:** every call needs an explicit "Share to my assistant" action
  before it's queryable. The predictable recurring failure mode is *silent incompleteness*: "why
  doesn't Claude know about yesterday's call?" — because it wasn't shared, and the assistant can't
  tell the user what it can't see. Mitigations (each sliding toward Option C): a share prompt at
  call end, bulk-share, or a "share all future calls" toggle — the last of which *is* Option C
  with extra steps.
- **What it buys:** works on phone, claude.ai web, ChatGPT web; revocation is a real, visible
  control (share list + revoke → 410), which privacy-conscious users will value.

### Option C — full sync: medium setup, best ongoing UX

- **Setup (once):** account + one big consent moment ("sync my calls to Nugget's cloud") +
  connector OAuth (same Claude-easy / ChatGPT-dev-mode caveats as B). Matches the mental model
  users import from Granola/Fireflies — "connect it and everything's there," five minutes.
- **Ongoing:** the best of the three — zero ceremony, full history queryable, cross-call questions
  actually answerable (with the RAG tool), works everywhere including phone.
- **The UX cost is the consent moment itself** and who it filters out: the privacy-sensitive
  users Nugget's positioning attracts are exactly the ones the big scary sync modal loses. C's UX
  is optimal for the users least likely to be ours.

**Net:** A is the least total friction *for the users it can reach* (one-time install, then
invisible) but excludes web/phone/ChatGPT users entirely. B has acceptable setup but the worst
week-two experience — per-call sharing is a chore users will forget, then blame the product for
"missing" calls. C is the smoothest ongoing experience and the hardest consent sell. This is
another way of saying the phasing: A serves the reachable audience at near-zero friction now; B's
recurring-friction problem is real and should be designed (share-at-call-end prompt) rather than
denied; C is what B's mitigations asymptotically become if demand proves out.

---

## 7. Tradeoff matrix

| | A: Local MCP | B: Explicit-share remote | C: Full cloud sync |
|---|---|---|---|
| claude.ai web / ChatGPT web | ❌ | ✅ | ✅ |
| Claude Desktop / Code / Cursor | ✅ | ✅ | ✅ |
| Transcripts leave device | Never | Only explicitly-shared | All (opt-in) |
| Legal change | None | Minor amendment + re-prompt | Major re-paper + re-prompt |
| Violates current non-goals / thin-backend rule | No | No (uses the explicit-share door) | Yes |
| New identity/OAuth work | None | Large (user accounts + OAuth provider) | Large |
| Cross-call RAG ("query my calls") | Local FTS only (LLM-RAG possible later via proxy) | Over shared subset | ✅ full |
| Backend storage of call content | None | Sealed blobs, explicit-share only (→ R2) | Full per-user corpus |
| Backend migration required | None | None — harden in place (blobs → R2, Litestream backup, key separation) | Yes — Postgres(+pgvector) + R2 + multi-machine HA re-platform |
| Infra cost @ 1k users | $0 (user's disk) | ~$5–20/mo | ~$50–150/mo + on-call/DR burden |
| Backup/DR obligation | User's problem (their machine, their Time Machine) | Real but small (revocable blobs) | Full data-service obligations (retention, deletion guarantees, DR) |
| New per-query COGS | None (FTS is free; optional RAG rides existing proxy) | None beyond existing proxy | Embeddings (negligible) + LLM per `query_my_calls` answer |
| UX difficulty (overall) | **Low** — for reachable users; but excludes web/phone/ChatGPT | **High** — recurring per-call share chore | **Low-Medium** — easiest daily use, hardest consent sell |
| Setup UX | ~2 min, no account/OAuth (`.mcpb` one-click; per machine) | Account + paste-URL OAuth (ChatGPT Dev Mode = awkward) | Same as B + one big sync-consent moment |
| Ongoing UX | Invisible (ask Claude) — but desktop-only, no ChatGPT | **Per-call share ceremony**; "missing calls" confusion | Zero ceremony, full history, works everywhere |
| Third-party review to ship | None (sideload/config) | None (paste-URL / Dev Mode) | None (same) |
| Directory listing (optional) | `.mcpb` Desktop category — least paperwork | Claude directory review (OAuth + policy + test accounts) | Same as B + deeper privacy/data-handling scrutiny |
| Effort | ~1–2 wk | ~4–6 wk | ~2–3 mo |
| Differentiation | High (nobody local-first) | Medium | None (parity) |

---

## 8. Recommendation

**Phase 1 — Local MCP (Option A).** It's the only option with no privacy/legal cost, it's small,
and it converts our architectural constraint (local-first) into the marketing story instead of an
apology. Prerequisites in the same push: wire `store/crypto.rs` field-level encryption (the DB is
about to become a first-class integration surface), `integrations.mcp.enabled` settings flag
default **off**, consent copy at enable time, telemetry events (`mcp_enabled`, `mcp_tool_called`
{tool enum, count} — no content, per the telemetry rule).

**Phase 2 — Explicit-share remote MCP (Option B),** sequenced with the already-planned
teammate-sharing work since they share the account-linking and share-client build. Gate the start
on Phase-1 signal: if dogfooders actually connect Claude Desktop and query calls, web reach is
worth the OAuth-provider investment.

**Option C only as a deliberate strategy decision** — with beta evidence that per-call sharing
friction is killing usage, and priced with the legal re-paper and compliance surface included. If
we go there, the differentiated version is the **`query_my_calls` RAG tool over the coaching
layer** (patterns across reports, not just transcript search) — that's the thing Granola can't do,
because they don't have a methodology layer.

**Do regardless:** JSON/markdown session export (hours of work, unlocks manual workflows today).

## 9. Open questions

1. Who is actually asking? Zero dogfood signal yet on "I want my calls in Claude/ChatGPT" — worth
   one round of user asks before Phase 2's bigger spend.
2. Claude-only first? Every current user of a *local* MCP is effectively a Claude Desktop / Claude
   Code / Cursor user; ChatGPT reach only materializes in Phase 2. Fine to say so.
3. Scoping granularity for Phase 1: all-sessions vs. per-mode exclusions (e.g. exclude Practice
   sessions by default? probably yes — `is_practice` filter) vs. per-session toggles.
4. Should the local MCP expose *write* tools ever (e.g. "annotate this session from Claude")?
   Recommend: no for v1 — read-only keeps the trust story clean and directory review simple.
5. Directory listing ambitions (Claude Connectors Directory requires a remote server or `.mcpb`
   Desktop listing; Fireflies et al. are already there) — decide at Phase 2.
6. Legal review of the Phase-2 amendment wording before any desktop upload code merges.
