import { Fragment, useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { open } from "@tauri-apps/plugin-shell";
import { AlertTriangle } from "lucide-react";
import Button from "@/components/Button";
import Card from "@/components/Card";
import ModePickerModal from "@/components/ModePickerModal";
import type { PickerSelection } from "@/components/ModePickerModal";
import { startCallFromPicker } from "@/lib/startSession";
import { useActiveSession } from "@/context/ActiveSessionContext";
import {
  getCompanyCallHistory,
  getEventPreps,
  recordUpcomingCallStarted,
  saveEventPrep,
  type CompanyCallHistory,
  type EventPrep,
  type UpcomingEvent,
} from "@/lib/ipc";
import { useUpcomingEvents } from "@/lib/useUpcomingEvents";

const PREVIEW = 3; // Home
const INITIAL = 5; // Calls, before "Show more"

function fmtTime(ts: number): string {
  try {
    return new Intl.DateTimeFormat(undefined, {
      hour: "numeric",
      minute: "2-digit",
    }).format(new Date(ts));
  } catch {
    return new Date(ts).toLocaleTimeString();
  }
}

function dayGroup(ts: number): string {
  const startOfDay = (x: Date): number =>
    new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diffDays = Math.round(
    (startOfDay(new Date(ts)) - startOfDay(new Date())) / 86_400_000,
  );
  if (diffDays <= 0) return "Today";
  if (diffDays === 1) return "Tomorrow";
  try {
    return new Intl.DateTimeFormat(undefined, { weekday: "long" }).format(new Date(ts));
  } catch {
    return "Later";
  }
}

/** Mirror the session-title format used by the meeting/reminder flows so a
 *  session started here gets a complete title on first insert. */
function composeTitle(title: string): string | undefined {
  const trimmed = title.trim();
  if (!trimmed) return undefined;
  try {
    const stamp = new Intl.DateTimeFormat(undefined, {
      month: "short",
      day: "numeric",
      year: "numeric",
      hour: "numeric",
      minute: "2-digit",
    }).format(new Date());
    return `${trimmed} · ${stamp}`;
  } catch {
    return trimmed;
  }
}

/// Presentational Upcoming list (assumes `events` is non-empty). Renders
/// grouped Today/Tomorrow rows with Start-now (→ mode picker → record) and
/// Join. "full" adds a Show-more expander; "preview" caps at 3 with a
/// See-all. Headless — the caller supplies the section/heading.
export function UpcomingCallsList({
  events,
  variant,
  onSeeAll,
}: {
  events: UpcomingEvent[];
  variant: "full" | "preview";
  onSeeAll?: () => void;
}): JSX.Element {
  const navigate = useNavigate();
  const { refresh: refreshActiveSession } = useActiveSession();
  const [expanded, setExpanded] = useState(false);
  const [pending, setPending] = useState<UpcomingEvent | null>(null);
  const [starting, setStarting] = useState(false);
  const [preps, setPreps] = useState<Record<string, EventPrep>>({});
  const [editing, setEditing] = useState<UpcomingEvent | null>(null);
  const [draftNotes, setDraftNotes] = useState("");
  const [draftCompany, setDraftCompany] = useState("");
  const [savingPrep, setSavingPrep] = useState(false);
  const [editingKey, setEditingKey] = useState(false);
  // A weak derivation (lone freemail address) shown for confirmation. Never
  // saved unless the founder accepts it — this is the case that picked the
  // founder's own personal address and threaded their calls to each other.
  const [keyUnconfirmed, setKeyUnconfirmed] = useState(false);
  const [history, setHistory] = useState<CompanyCallHistory | null>(null);

  const limit = variant === "preview" ? PREVIEW : expanded ? events.length : INITIAL;
  const shown = events.slice(0, limit);
  const hidden = events.length - shown.length;

  const groups: { day: string; items: UpcomingEvent[] }[] = [];
  for (const ev of shown) {
    const day = dayGroup(ev.start_ts);
    const last = groups[groups.length - 1];
    if (last && last.day === day) last.items.push(ev);
    else groups.push({ day, items: [ev] });
  }

  // Saved notes for the visible events. Events are ephemeral; the prep rows
  // are the only durable thing keyed by event id. Keyed by the joined ids so
  // a poll that returns the same events doesn't refetch.
  const eventIdsKey = events.map((e) => e.id).join(",");
  useEffect(() => {
    if (!eventIdsKey) return;
    getEventPreps(eventIdsKey.split(","))
      .then((rows) => {
        const map: Record<string, EventPrep> = {};
        for (const r of rows) map[r.eventId] = r;
        setPreps(map);
      })
      .catch(() => {});
  }, [eventIdsKey]);

  function openEditor(ev: UpcomingEvent): void {
    const prep = preps[ev.id];
    setEditing(ev);
    setEditingKey(false);
    setKeyUnconfirmed(false);
    setDraftNotes(prep?.notes ?? "");
    setDraftCompany(prep?.companyDomain ?? "");
    setHistory(null);
    // Prior calls with this company — from the saved key if there is one,
    // else derived from the invite's attendee emails.
    getCompanyCallHistory({
      companyDomain: prep?.companyDomain ?? undefined,
      attendeeEmails: ev.attendee_emails,
    })
      .then((h) => {
        setHistory(h);
        // Show the derived key so the founder can see (and correct) the
        // match — but a weak one stays a question until they accept it.
        if (h.domain && !(prep?.companyDomain ?? "").trim()) {
          setDraftCompany(h.domain);
          setKeyUnconfirmed(h.needsConfirmation);
        }
      })
      .catch(() => {});
  }

  /// Whether the founder has written context for this event. Deliberately
  /// keyed on notes only: `companyDomain` is usually auto-derived from the
  /// invite, so counting it would mark almost every call "done" and the cue
  /// would never appear on the calls that actually need it.
  function hasContext(eventId: string): boolean {
    return Boolean(preps[eventId]?.notes?.trim());
  }

  async function handleSavePrep(): Promise<void> {
    if (!editing || savingPrep) return;
    setSavingPrep(true);
    try {
      // An unconfirmed guess is dropped rather than written: no key at
      // all is strictly better than the wrong one, which silently threads
      // unrelated calls and feeds the coach facts about the wrong people.
      await saveEventPrep(editing.id, draftNotes, keyUnconfirmed ? "" : draftCompany);
      const cleared = !draftNotes.trim() && !draftCompany.trim();
      setPreps((prev) => {
        const next = { ...prev };
        if (cleared) {
          delete next[editing.id];
        } else {
          next[editing.id] = {
            eventId: editing.id,
            notes: draftNotes.trim() || null,
            companyDomain: draftCompany.trim() || null,
            updatedAt: new Date().toISOString(),
          };
        }
        return next;
      });
      setEditing(null);
    } catch (e) {
      console.error("Failed to save event prep:", e);
    } finally {
      setSavingPrep(false);
    }
  }

  async function handlePick(selection: PickerSelection): Promise<void> {
    if (!pending || starting) return;
    setStarting(true);
    try {
      void recordUpcomingCallStarted();
      const sid = await startCallFromPicker(selection, {
        title: composeTitle(pending.title),
        attendeeEmails: pending.attendee_emails,
        calendarEventId: pending.id,
      });
      void refreshActiveSession();
      setPending(null);
      navigate(`/session/live?sid=${encodeURIComponent(sid)}`);
    } catch (e) {
      console.error("Failed to start session from upcoming call:", e);
    } finally {
      setStarting(false);
    }
  }

  function join(ev: UpcomingEvent): void {
    if (ev.join_url) void open(ev.join_url).catch(() => {});
  }

  return (
    <>
      <Card className="mt-3 divide-y divide-border-subtle">
        {groups.map((g) => (
          <Fragment key={g.day}>
            <div className="bg-surface-1/40 px-4 py-1.5 text-[11px] uppercase tracking-wider text-text-faint">
              {g.day}
            </div>
            {g.items.map((ev) => (
              <div key={ev.id}>
                <div className="flex items-center gap-3 px-4 py-3">
                  <div className="w-16 shrink-0 text-xs text-text-faint">
                    {fmtTime(ev.start_ts)}
                  </div>
                  <div className="flex-1 truncate text-sm text-text-primary">{ev.title}</div>
                  <Button
                    size="sm"
                    variant={hasContext(ev.id) ? "ghost" : "outline-accent"}
                    title={
                      hasContext(ev.id)
                        ? "Edit the context the coach will use on this call"
                        : "Add call context — what the coach should know before this call"
                    }
                    onClick={() =>
                      editing?.id === ev.id ? setEditing(null) : openEditor(ev)
                    }
                  >
                    {hasContext(ev.id) ? (
                      <span className="inline-flex items-center gap-1.5">
                        <span aria-hidden="true" className="text-signal-ok">
                          &#x2713;
                        </span>
                        Call context
                      </span>
                    ) : (
                      <span className="inline-flex items-center gap-1.5">
                        {/* Amber, not red: missing context is an opportunity,
                            not an error. A red badge on every un-prepped call
                            trains people to ignore the colour that should mean
                            something is broken. */}
                        <AlertTriangle
                          size={13}
                          className="shrink-0 text-signal-warn"
                          aria-hidden="true"
                        />
                        Add call context
                      </span>
                    )}
                  </Button>
                  {ev.join_url && (
                    <Button size="sm" variant="ghost" onClick={() => join(ev)}>
                      Join
                    </Button>
                  )}
                  <Button size="sm" variant="primary" onClick={() => setPending(ev)}>
                    Start now
                  </Button>
                </div>
                {editing?.id === ev.id && (
                  <div className="border-t border-border-subtle/60 bg-surface-1/30 px-4 py-3">
                    <div className="flex flex-col gap-2">
                      <textarea
                        value={draftNotes}
                        onChange={(e) => setDraftNotes(e.target.value)}
                        rows={3}
                        maxLength={4000}
                        autoFocus
                        placeholder="What should the coach know before this call? Who you're meeting, what you want to learn, what to watch for…"
                        className="w-full resize-none rounded-lg border border-border-subtle bg-surface-0 px-3 py-2 text-xs text-text-primary placeholder:text-text-faint focus:border-accent/60 focus:outline-none"
                      />
                      {/* Not a recipient field. This is the key that links
                          this call to past calls with the same counterpart —
                          usually derived from the invite. Rendered as a
                          read-only chip because a bare text input prefilled
                          with an email address reads as "To:", which is
                          exactly how it was being misread. */}
                      {editingKey ? (
                        <input
                          type="text"
                          value={draftCompany}
                          onChange={(e) => setDraftCompany(e.target.value)}
                          maxLength={200}
                          autoFocus
                          onBlur={() => setEditingKey(false)}
                          placeholder="acme.com"
                          className="w-full rounded-lg border border-border-subtle bg-surface-0 px-3 py-2 text-xs text-text-primary placeholder:text-text-faint focus:border-accent/60 focus:outline-none"
                        />
                      ) : draftCompany.trim() ? (
                        // We have a key. Say what it DOES for the user, not
                        // what it links — "Links past calls with X" described
                        // the mechanism and left people unsure what to do.
                        <div className="flex flex-wrap items-center gap-2 px-1 py-1 text-[11px] text-text-faint">
                          {keyUnconfirmed ? (
                            <>
                              <span>Is this who you&rsquo;re meeting?</span>
                              <span className="rounded border border-border-subtle bg-surface-0 px-1.5 py-0.5 font-mono text-[10px] text-text-muted">
                                {draftCompany.trim()}
                              </span>
                              <button
                                type="button"
                                onClick={() => setKeyUnconfirmed(false)}
                                className="text-accent hover:opacity-80"
                              >
                                yes
                              </button>
                              <button
                                type="button"
                                onClick={() => {
                                  setDraftCompany("");
                                  setKeyUnconfirmed(false);
                                }}
                                className="text-text-muted hover:text-text-primary"
                              >
                                no, that&rsquo;s me
                              </button>
                            </>
                          ) : (
                            <>
                              <span>
                                Your coach will remember your past calls with
                              </span>
                              <span className="rounded border border-border-subtle bg-surface-0 px-1.5 py-0.5 font-mono text-[10px] text-text-muted">
                                {draftCompany.trim()}
                              </span>
                            </>
                          )}
                          <button
                            type="button"
                            onClick={() => {
                              setKeyUnconfirmed(false);
                              setEditingKey(true);
                            }}
                            className="text-text-muted hover:text-text-primary"
                          >
                            change
                          </button>
                        </div>
                      ) : (
                        // Nothing derived — usually a meeting with no external
                        // attendees on the invite. "not set" was noise that
                        // asked the founder to solve a problem they don't have,
                        // so the row only offers the action.
                        <button
                          type="button"
                          onClick={() => setEditingKey(true)}
                          className="px-1 py-1 text-left text-[11px] text-text-faint transition-colors hover:text-text-muted"
                        >
                          + Link this to past calls with a company
                        </button>
                      )}
                      {history && history.calls.length > 0 && (
                        <div className="rounded-lg border border-border-subtle/60 bg-surface-0/60 px-3 py-2">
                          <div className="text-[11px] uppercase tracking-wider text-text-faint">
                            Previously with {history.domain}
                          </div>
                          {history.calls.map((c) => (
                            <div key={c.sessionId} className="mt-1.5">
                              <div className="text-[11px] text-text-muted">
                                {c.startedAt.split("T")[0]} · {c.title}
                              </div>
                              {c.headline && (
                                <div className="text-xs text-text-primary">{c.headline}</div>
                              )}
                              {c.nextSteps.length > 0 && (
                                <div className="text-[11px] text-text-muted">
                                  Agreed: {c.nextSteps.join(" · ")}
                                </div>
                              )}
                            </div>
                          ))}
                          <div className="mt-1.5 text-[10px] text-text-faint">
                            The live coach carries this history into the call automatically.
                          </div>
                        </div>
                      )}
                      <div className="flex items-center justify-end gap-2">
                        <Button size="sm" variant="ghost" onClick={() => setEditing(null)}>
                          Cancel
                        </Button>
                        <Button
                          size="sm"
                          variant="primary"
                          disabled={savingPrep}
                          onClick={() => void handleSavePrep()}
                        >
                          {savingPrep ? "Saving…" : "Save call context"}
                        </Button>
                      </div>
                    </div>
                  </div>
                )}
              </div>
            ))}
          </Fragment>
        ))}
      </Card>

      {variant === "full" && hidden > 0 && (
        <button
          type="button"
          onClick={() => setExpanded(true)}
          className="mt-2 text-xs text-text-muted transition-colors hover:text-text-primary"
        >
          Show {hidden} more
        </button>
      )}
      {variant === "preview" && onSeeAll && events.length > PREVIEW && (
        <button
          type="button"
          onClick={onSeeAll}
          className="mt-2 text-xs text-text-muted transition-colors hover:text-text-primary"
        >
          See all ({events.length}) →
        </button>
      )}

      <ModePickerModal
        open={pending !== null}
        onSelect={(selection) => void handlePick(selection)}
        onCancel={() => setPending(null)}
        meetingTitle={pending?.title}
        starting={starting}
        initialNotes={pending ? preps[pending.id]?.notes : null}
        initialCompany={pending ? preps[pending.id]?.companyDomain : null}
      />
    </>
  );
}

/// Self-fetching Upcoming section for the Calls page: owns the hook, renders
/// its own "Upcoming" heading, and shows an empty state when connected with
/// nothing in the next 24h. Self-renders null when not connected (the
/// connect banner handles that nudge).
export default function UpcomingCalls(): JSX.Element | null {
  const { connected, events, loading } = useUpcomingEvents();

  if (!connected || (loading && events.length === 0)) return null;

  return (
    <section className="mt-8">
      <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">Upcoming</h2>
      {events.length === 0 ? (
        <p className="mt-2 text-xs text-text-faint">No calls in the next 24 hours.</p>
      ) : (
        <UpcomingCallsList events={events} variant="full" />
      )}
    </section>
  );
}
