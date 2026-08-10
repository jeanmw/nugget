# Automatic counterpart association, founder website context, practice mode cleanup

**Date:** 2026-08-10
**Status:** Approved design, not yet implemented

Three independent changes, specified together because they were scoped in one
session and two of them touch the founder profile in Settings.

- **Part A.** Counterpart association becomes fully automatic. Manual domain
  entry is removed from both surfaces that offer it, and a per-event "remove"
  replaces the per-event "change".
- **Part B.** The founder's own website can be fetched into an editable
  context block that rides along on every call, behind a toggle.
- **Part C.** Practice loses the Auto-detect mode option and gains a link to
  build a custom mode.

Each part is independently shippable and they can land in any order.

---

## Part A: counterpart association becomes automatic

### Problem

Cross-call memory keys on `sessions.counterpart_domain`. Today the founder can
type that key by hand in two places, and neither is doing useful work:

1. `UpcomingCalls.tsx` has a `+ Link to past calls with a company` entry point
   that opens a text input (`UpcomingCalls.tsx:290-301`, gated by `editingKey`).
2. `ModePickerModal.tsx:379-386` has a second input, "Links past calls with,
   e.g. acme.com", inside the collapsed "Add context for this call" section. It
   is prefilled from the same event prep row (`UpcomingCalls.tsx:415`).

The key is already derived automatically from the invite's attendee emails,
both when the editor opens (`getCompanyCallHistory`) and again at session start
(`derive_counterpart_domain`, `commands.rs:6707-6725`). The typed value is only
ever an override sitting on top of that derivation.

What is genuinely missing is the opposite control. `company_domain: null`
already means "derive it from the attendees", so there is no way to express
"do not key this call at all". A founder who sees a wrong association has no
way to switch it off.

### Design

**Manual entry is removed from both surfaces.** The `editingKey` state, its
text input, and both `change` buttons come out of `UpcomingCalls.tsx`. The
`company` input, its state, and the `initialCompany` prop come out of
`ModePickerModal.tsx`, and `company` drops from `PickerSelection`. The picker's
notes textarea is untouched.

**Two panels survive, each gaining `remove`.**

| Condition | Renders |
|---|---|
| Prior calls found | `Previously with {domain}` + the call list + `remove` |
| Key derived, no prior calls | `Linked to {domain}, no earlier calls yet` + `remove` |
| Association removed | `Not linked to past calls` + `undo` |
| No key derivable | nothing |

The second row is retained deliberately. It is the only place a wrong key
(a personal address picked as the counterpart) becomes visible *before* it
feeds anything to the coach.

The third row is required, not a nicety. With manual entry gone from every
surface, an un-undoable remove would make a mis-click permanently unlinkable.
Undo is what makes removal safe rather than destructive.

**Persistence.** New column on the local SQLite `event_prep` table:

```sql
counterpart_disabled INTEGER NOT NULL DEFAULT 0
```

Added via the existing `add_column_if_missing` helper (`store/mod.rs:471`), which
is how every additive column in this schema has shipped. It threads through
`EventPrepRow`, `upsert_event_prep`, `get_event_prep`, `get_event_preps`, the
`save_event_prep` command, and the `EventPrep` TS type.

A separate flag is necessary because `company_domain` has no spare value that
means "off": `null` is already "derive it", and an empty string is trimmed to
`null` on write.

**`upsert_event_prep` delete semantics change.** It currently deletes the row
when notes and domain are both empty (`store/mod.rs:1896-1901`). A row carrying
only `counterpart_disabled = 1` must survive, so the condition becomes
"all three empty".

**Resolution at session start.** `attach_precall_context` resolves the key as
`manual` then `prep.company_domain` then `derived` (`commands.rs:6727-6753`).
A disabled prep short-circuits the whole chain to `None`, so
`merge_precall_context` writes no key and cross-call memory stays empty for
that call. The `manual` arm disappears along with the picker field, leaving
saved-prep then derived.

**The editor stops writing derived domains.** Today a derivation is prefilled
into `draftCompany` and saved back to the prep row. That write is redundant:
session start derives the same key from the same attendee emails through the
same function. After this change the editor writes `notes` and
`counterpart_disabled` only. Existing `company_domain` values are still read
and still honored, so rows written by older builds keep working.

### Files touched

| File | Change |
|---|---|
| `apps/desktop/src-tauri/src/store/mod.rs` | column, migration, DTO, upsert delete condition |
| `apps/desktop/src-tauri/src/commands.rs` | `save_event_prep` arg, `attach_precall_context` short-circuit, drop `manual` arm |
| `apps/desktop/src/components/UpcomingCalls.tsx` | drop `editingKey` + input + `change`, add `remove` / `undo` |
| `apps/desktop/src/components/ModePickerModal.tsx` | drop `company` field, state, `initialCompany` prop |
| `apps/desktop/src/lib/ipc.ts` | `EventPrep` type, `saveEventPrep` signature |
| `apps/desktop/src/lib/startSession.ts` | `PickerSelection` loses `company` |

### Tests

- Rust: a disabled prep yields no `counterpart_domain` even when attendee
  emails would derive one.
- Rust: a prep row holding only `counterpart_disabled` survives upsert rather
  than being deleted.
- Rust: a legacy row with a saved `company_domain` and no disable flag still
  resolves to that domain.
- Frontend: remove then undo round-trips to the pre-removal state.
- Frontend: no domain input renders in either surface.

---

## Part B: founder website context

### Problem

`settings.founder.website` is identity-only. Its sole consumer is
`SelfIdentity.site` in `derive_counterpart_domain`, used to exclude the
founder's own domain from counterpart keying. It is never fetched and never
reaches a prompt, which `docs/DECISIONS.md:1131` records as a deliberate
choice.

That choice is now being revisited: the founder should be able to pull context
off their own site into every call, with a toggle controlling whether it is
included.

### Design

**Settings UI.** The website field gains a `Fetch` button. The result lands in
an editable "From your site" textarea with a last-fetched date and an
`Include this in my calls` toggle.

```
Your company or product website
[ nugget.rocks                    ]  [ Fetch ]

From your site                  last fetched Aug 10
┌────────────────────────────────────────────────┐
│ (editable extraction)                          │
└────────────────────────────────────────────────┘
[x] Include this in my calls
```

Editable rather than read-only is the load-bearing choice. A marketing site is
positioning copy, which is the exact register the coach exists to flag. The
human filter is what makes piping it into a prompt safe, and it is the
mitigation for objection (1) in `DECISIONS.md:1111`.

**Settings data model.** Three fields on `settings.founder`:

| Field | Type | Notes |
|---|---|---|
| `website_context` | `Option<String>` | the edited extraction |
| `website_context_fetched_at` | `Option<String>` | RFC3339 |
| `website_context_source` | `Option<String>` | the URL it was fetched from |
| `include_website_context` | `bool` | defaults true, inert until a fetch happens |

**Staleness is surfaced, never resolved automatically.** Because the fetch is
manual and the text is hand-editable, stored context can drift from the site
it describes in two different ways, and only one of them is serious. A
redesigned site still describes the same business, so age is a suggestion:
past six months the fetched-at line adds a passive "worth re-fetching". A
*changed URL* usually means a different business, so the stored text is wrong
rather than dated, and nothing else surfaces it, since the fetched-at date
still reads as recent for a site no longer in the field. Comparing
`website_context_source` against `website` catches it and shows an explicit
mismatch warning.

Neither case auto-clears or auto-refetches. Both would wipe the founder's
edits, and those edits are the mechanism keeping marketing copy out of the
prompt. The founder is told, and the re-fetch is one click away.

Kept separate from `what_youre_working_on` rather than merged into it. That
separation is what lets each prompt call site opt in individually, and it keeps
the typed field's meaning intact.

**Backend.** `founder_context` joins the `purpose` enum in `ingestSchema`
(`services/backend/src/routes/modes.ts:140-145`) alongside a
`FOUNDER_CONTEXT_PROMPT` constant. No new route, no migration, no change to
`safeFetchUrl`, so all existing SSRF guards, redirect capping, content-type
allowlist, and size caps apply unchanged. It deploys independently of the
desktop, and the enum's existing default keeps older desktops working.

The prompt returns **short prose**, not the structured shape `call_context`
produces, because the founder edits this text by hand. It asks for what they
build, who for, and house vocabulary, and explicitly excludes positioning
claims, testimonials, and pricing. Reusing `call_context` was rejected: its
`THEY CLAIM (assertions from their own site, not verified)` quarantine is
built for a counterpart's site and reads as nonsense pointed at your own.

**Desktop command.** `fetch_founder_website_context(url)` calls the existing
`ingest_url_with_purpose(app, url, "founder_context")` and returns the summary
for the user to edit. It does not write settings; the existing explicit Settings
save does that.

**Prompt wiring.** `compose_system_prompt` (`coach/mod.rs:139`) gains a
`website_context: Option<&str>` parameter, rendered as a labelled subsection
inside the existing `## Founder context` block. It is explicitly
**description-tier**: no nudge authority, and it may not be used to fill gaps
about the other party. That is the same permission the block already applies to
typed descriptions, and the label states the provenance so the model knows this
text was scraped rather than written by the founder.

Call sites read the value as:

```rust
let website_ctx = settings.founder.include_website_context
    .then(|| settings.founder.website_context.clone())
    .flatten();
```

Five sites read `what_youre_working_on` today and all five receive the new
value: `commands.rs:4010`, `4492`, `5655`, `8437`, `10458`.

**Practice.** Per an explicit product decision, the website context also flows
into `practice::persona::founder_background` (`commands.rs:4559`).

This is a known tension, recorded here so it is diagnosable later. That
function's Discovery branch states the character "has NOT seen their product
and knows nothing about the founder or their company beyond what the founder
says out loud in THIS conversation" (`practice/persona.rs:204-205`). Feeding it
a product description and then instructing it to ignore that description makes
the rule work harder than it does today. The carve-out is textual, so it can
hold, but if discovery rehearsals start feeling like the subject knows too
much, this is the first thing to examine. The existing carve-out assertions in
`persona.rs` are extended to cover website content specifically, not just typed
context.

### Files touched

| File | Change |
|---|---|
| `services/backend/src/routes/modes.ts` | `founder_context` enum value + prompt constant |
| `apps/desktop/src-tauri/src/store/settings.rs` | three founder fields |
| `apps/desktop/src-tauri/src/commands.rs` | fetch command, five call sites |
| `apps/desktop/src-tauri/src/coach/mod.rs` | `website_context` param + block rendering |
| `apps/desktop/src-tauri/src/practice/persona.rs` | website context into `founder_background` |
| `apps/desktop/src/routes/Settings.tsx` | fetch button, textarea, toggle, corrected copy |
| `apps/desktop/src/routes/Onboarding.tsx` | corrected copy at line 455 |
| `apps/desktop/src/lib/ipc.ts` | command binding + settings type |

### Tests

- Rust: the block renders when the toggle is on and content exists, and is
  absent when the toggle is off, when content is empty, and when both are.
- Rust: the rendered block carries description-tier language.
- Rust: the Discovery persona carve-out holds with website content present.
- Backend: `founder_context` returns prose; an unknown purpose is rejected;
  the default purpose is unchanged for older clients.
- Frontend: fetch populates the textarea; edits survive save and reload.

---

## Part C: practice mode options

### Problem

Practice offers Auto-detect as a call type (`Practice.tsx:46`, and in the
persona editor's call-type list at `Practice.tsx:176`). Practice sessions
cannot auto-detect anything: `live_selector_eligible` hard-refuses
`is_practice`, so the selector provably never spawns. Choosing it silently
yields General mode's observation-only coach, which spawns no guidance pipeline
and whose prompt is two observation rules. The option advertises a mechanism
the session structurally cannot run.

Separately, the mode row lists builtins and saved custom modes but offers no
way to create one, unlike `ModePickerModal`, which has had a
`handleCreateNew` since it shipped (`ModePickerModal.tsx:223-226`).

### Design

**Remove Auto-detect.** `GENERAL_MODE` drops from `BUILTIN_CHIPS` and from
`callTypeOptions`.

Two follow-ons, both benign. The default mode is `FUNDRAISING_MODE`
(`Practice.tsx:90`), so no default breaks. Personas already scoped to
`general` keep working: general is a wildcard in the persona filter, so they
still show against every call type.

**Create-your-own link.** A chip at the end of the mode row, after the custom
modes, navigating to `/modes?new=1`.

```
What kind of call
[Discovery] [Sales] [Fundraising] [<custom modes>]  [+ Build your own]
```

`Modes.tsx` learns to read `?new=1` and open its existing `openCreate()` editor
(`Modes.tsx:301-302`) directly, so the link lands on the creation form rather
than the list. `ModePickerModal`'s existing plain `/modes` navigation is left
alone; adopting the param there is a separate cleanup.

### Files touched

| File | Change |
|---|---|
| `apps/desktop/src/routes/Practice.tsx` | drop `GENERAL_MODE` chip + call-type option, add link chip |
| `apps/desktop/src/routes/Modes.tsx` | read `?new=1`, open create editor |

### Tests

- Frontend: no Auto-detect chip renders; the three curated builtins do.
- Frontend: `/modes?new=1` opens the editor directly.

---

## Telemetry

Per the standing rule that every new user-facing action gets an event in the
same PR. All are counts, enums, and bools, with no content, matching the
constraint that the Rust `Event` enum carries no `String` content fields.

| Event | Attrs |
|---|---|
| `founder_website_context_fetched` | `chars` (length only), `ok` |
| `founder_website_context_toggled` | `enabled` |
| `counterpart_association_removed` | none |
| `counterpart_association_restored` | none |
| `practice_create_mode_clicked` | none |

Each needs its matching Zod entry in `services/backend/src/routes/telemetry.ts`.
A desktop event with no backend schema entry 400s the entire batch it rides in,
so the two must ship together.

## Docs

- `Settings.tsx` and `Onboarding.tsx` copy currently says the website "is never
  fetched". This becomes false in Part B and must change in the same commit.
- `docs/DECISIONS.md`: a dated entry covering all three parts. It supersedes the
  "Consciously not done" note at line 1131 and should say what changed and why,
  not silently contradict it.
- `CLAUDE.md`: the founder-context paragraph, the cross-call memory paragraph
  describing the `not these? change` correction path, and the practice mode
  picker description.

## Out of scope

- A global per-company block list. Removal is per calendar event.
- Re-fetching the website automatically or on a schedule. Fetch is manual.
- Changing `ModePickerModal`'s `/modes` navigation to use `?new=1`.
- Any change to `safeFetchUrl` or the two existing ingest purposes.

## Open risks

1. **Discovery persona knowledge leak** (Part B). Accepted with eyes open, see
   above. Mitigated by prompt rules and test assertions, not by structure.
2. **Removal is per event instance.** A recurring meeting whose instances carry
   distinct ids needs removing per instance. Acceptable now; revisit if it
   annoys in dogfood.
3. **Backend and desktop ship separately** (Part B). The desktop must handle a
   backend that does not yet know `founder_context`, which surfaces as a failed
   fetch and an empty textarea. Deploy the backend first.
