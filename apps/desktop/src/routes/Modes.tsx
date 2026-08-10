import { useCallback, useEffect, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import Button from "@/components/Button";
import Card from "@/components/Card";
import ModeEditor from "@/components/ModeEditor";
import PageHeader from "@/components/PageHeader";
import Breadcrumb from "@/components/Breadcrumb";
import ShareModeDialog from "@/components/ShareModeDialog";
import SubscribeFromLinkDialog from "@/components/SubscribeFromLinkDialog";
import { deleteCustomMode, detachCustomMode, listCustomModes } from "@/lib/ipc";
import type { CustomMode, ModeSubscriptionStatus } from "@/lib/types";

type EditorState =
  | { kind: "closed" }
  | { kind: "create" }
  | { kind: "edit"; mode: CustomMode };

function SubscriptionBadge({
  status,
}: {
  status: ModeSubscriptionStatus;
}): JSX.Element | null {
  if (status === "detached") return null;
  if (status === "active") {
    return (
      <span className="rounded-full border border-accent/40 bg-accent/10 px-2 py-0.5 text-[10px] font-medium uppercase tracking-wider text-accent">
        Subscribed
      </span>
    );
  }
  const label = status === "orphan" ? "Author deleted" : "No longer maintained";
  return (
    <span className="rounded-full border border-amber-500/40 bg-amber-500/10 px-2 py-0.5 text-[10px] font-medium uppercase tracking-wider text-amber-400">
      {label}
    </span>
  );
}

interface BuiltinModeInfo {
  emoji: string;
  label: string;
  oneLiner: string;
  accentColor: string;
  disabled?: boolean;
}

const BUILTIN_MODES: BuiltinModeInfo[] = [
  {
    emoji: "🔍",
    label: "Discovery call",
    oneLiner:
      "Customer interviews: past-behavior evidence, real problems over features, convert polite enthusiasm into commitments.",
    accentColor: "#14b8a6",
  },
  {
    emoji: "💼",
    label: "Sales call",
    oneLiner:
      "First commercial conversations: uncover real pain with cost, confirm value, lock a concrete next step.",
    accentColor: "#a855f7",
  },
  {
    emoji: "💰",
    label: "Fundraising pitch",
    oneLiner:
      "Investor pitches: answer directly with real numbers, project command and resilience, land a concrete next step.",
    accentColor: "#f59e0b",
  },
  {
    emoji: "🎧",
    label: "Auto-detect",
    oneLiner:
      "Detects the call type live and switches to the matching coach. Until then: neutral, factual observations — talk ratio, open questions, wind-down.",
    accentColor: "#64748b",
  },
];

function BuiltinModeCard({ info }: { info: BuiltinModeInfo }): JSX.Element {
  return (
    <Card className="overflow-hidden">
      <div className="flex items-start justify-between gap-4 px-6 py-4">
        <div className="flex min-w-0 items-start gap-3">
          <span
            className="flex h-10 w-10 shrink-0 items-center justify-center rounded-md text-xl"
            style={{ backgroundColor: `${info.accentColor}22` }}
          >
            {info.emoji}
          </span>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <div className="text-sm font-medium text-text-primary">
                {info.label}
              </div>
              <span className="rounded-full border border-border-subtle px-2 py-0.5 text-[10px] uppercase tracking-wider text-text-faint">
                Built-in
              </span>
              {info.disabled && (
                <span className="rounded-full border border-border-subtle bg-surface-2 px-2 py-0.5 text-[10px] uppercase tracking-wider text-text-faint">
                  Coming soon
                </span>
              )}
            </div>
            <div className="mt-1 text-xs text-text-muted">{info.oneLiner}</div>
          </div>
        </div>
      </div>
    </Card>
  );
}

interface ModeCardProps {
  mode: CustomMode;
  onEdit: () => void;
  onDelete: () => void;
  onShare: () => void;
  onDetach: () => void;
  detaching: boolean;
  highlight: boolean;
}

function ModeCard({
  mode,
  onEdit,
  onDelete,
  onShare,
  onDetach,
  detaching,
  highlight,
}: ModeCardProps): JSX.Element {
  const isSubscriber = mode.subscription_status !== undefined;
  const status = mode.subscription_status;
  const isStale = status === "degraded" || status === "orphan";

  return (
    <Card
      className={`overflow-hidden transition-shadow duration-700 ${
        highlight
          ? "ring-2 ring-accent/70 shadow-[0_0_0_4px_rgba(20,184,166,0.12)]"
          : "ring-0 ring-transparent"
      }`}
    >
      <div className="flex items-start justify-between gap-4 px-6 py-4">
        <div className="flex min-w-0 items-start gap-3">
          <span
            className="flex h-10 w-10 shrink-0 items-center justify-center rounded-md text-xl"
            style={{ backgroundColor: `${mode.accent_color}22` }}
          >
            {mode.emoji}
          </span>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <div className="text-sm font-medium text-text-primary">
                {mode.label}
              </div>
              {status && <SubscriptionBadge status={status} />}
            </div>
            <div className="mt-0.5 text-xs text-text-faint">
              {mode.persona}
            </div>
            <div className="mt-1 text-xs text-text-muted">
              {mode.one_liner}
            </div>
            <div className="mt-2 text-[10px] uppercase tracking-wider text-text-faint">
              {mode.coach_rules.length}{" "}
              {mode.coach_rules.length === 1 ? "rule" : "rules"} · v
              {mode.version}
            </div>
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {isSubscriber ? (
            <>
              <span title="Detach to edit" className="inline-flex">
                <Button size="sm" variant="ghost" disabled>
                  Edit
                </Button>
              </span>
              <Button
                size="sm"
                variant="outline"
                onClick={onDetach}
                disabled={detaching}
              >
                {detaching ? "Detaching…" : "Detach"}
              </Button>
            </>
          ) : (
            <>
              <Button size="sm" variant="ghost" onClick={onEdit}>
                Edit
              </Button>
              <Button size="sm" variant="ghost" onClick={onShare}>
                Share
              </Button>
            </>
          )}
          <Button size="sm" variant="ghost" onClick={onDelete}>
            Delete
          </Button>
        </div>
      </div>
      {isStale && (
        <div className="border-t border-amber-500/30 bg-amber-500/5 px-6 py-3 text-xs text-amber-300">
          {status === "orphan"
            ? "The author deleted this mode. Your local copy still works for sessions, but won't receive updates."
            : "The author revoked sharing. Your local copy still works for sessions, but won't receive updates."}
          {" "}Detach to convert it into your own editable copy, or delete to remove it.
        </div>
      )}
    </Card>
  );
}

export default function Modes(): JSX.Element {
  const [modes, setModes] = useState<CustomMode[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [editor, setEditor] = useState<EditorState>({ kind: "closed" });
  const [listError, setListError] = useState<string | null>(null);
  const [sharing, setSharing] = useState<CustomMode | null>(null);
  const [subscribeOpen, setSubscribeOpen] = useState(false);
  const [detachingId, setDetachingId] = useState<string | null>(null);
  const [highlightedId, setHighlightedId] = useState<string | null>(null);

  const cardRefs = useRef<Map<string, HTMLDivElement>>(new Map());
  // Set when a save completes; once the list re-renders with this mode
  // present we scroll to it and briefly flash it, then clear.
  const pendingScrollIdRef = useRef<string | null>(null);

  const refreshModes = useCallback(async () => {
    try {
      const list = await listCustomModes();
      setModes(list);
      setListError(null);
    } catch (e) {
      setListError(
        `Couldn't load custom modes: ${e instanceof Error ? e.message : String(e)}`,
      );
    } finally {
      setLoaded(true);
    }
  }, []);

  useEffect(() => {
    void refreshModes();
  }, [refreshModes]);

  // After a save, the editor closes and the list refreshes. Once the saved
  // mode shows up in the rendered list, scroll it into view and flash it so
  // the user sees where it went.
  useEffect(() => {
    const id = pendingScrollIdRef.current;
    if (!id) return;
    const el = cardRefs.current.get(id);
    if (!el) return;
    pendingScrollIdRef.current = null;
    const reduce =
      window.matchMedia?.("(prefers-reduced-motion: reduce)").matches === true;
    el.scrollIntoView({ behavior: reduce ? "auto" : "smooth", block: "center" });
    setHighlightedId(id);
    const t = window.setTimeout(() => setHighlightedId(null), 1800);
    return () => window.clearTimeout(t);
  }, [modes]);

  async function handleDetach(mode: CustomMode): Promise<void> {
    if (
      !window.confirm(
        `Detach "${mode.label}"? You'll get an editable copy that no longer tracks updates from the author. This can't be undone.`,
      )
    ) {
      return;
    }
    setDetachingId(mode.id);
    setListError(null);
    try {
      await detachCustomMode(mode.id);
      await refreshModes();
    } catch (e) {
      setListError(
        `Detach failed: ${e instanceof Error ? e.message : String(e)}`,
      );
    } finally {
      setDetachingId(null);
    }
  }

  async function handleDelete(mode: CustomMode): Promise<void> {
    const isSubscriber = mode.subscription_status !== undefined;
    const msg = isSubscriber
      ? "Remove this subscription? You'll lose access to the author's updates and the mode will disappear from your picker."
      : "Delete this custom mode? Sessions already started with it keep working. Anyone subscribed to it will see it as orphaned.";
    if (!window.confirm(msg)) return;
    try {
      await deleteCustomMode(mode.id);
      await refreshModes();
    } catch (e) {
      setListError(
        `Delete failed: ${e instanceof Error ? e.message : String(e)}`,
      );
    }
  }

  function openCreate(): void {
    setEditor({ kind: "create" });
  }

  const [searchParams, setSearchParams] = useSearchParams();

  // Consume the param on arrival so a later back-navigation does not
  // reopen the editor the user just closed.
  useEffect(() => {
    if (searchParams.get("new") !== "1") return;
    openCreate();
    setSearchParams({}, { replace: true });
  }, [searchParams, setSearchParams]);

  function openEdit(mode: CustomMode): void {
    setEditor({ kind: "edit", mode });
  }

  function closeEditor(): void {
    setEditor({ kind: "closed" });
  }

  const editorOpen = editor.kind !== "closed";

  return (
    <>
      <PageHeader
        title="Custom modes"
        leading={
          <Breadcrumb
            items={[{ label: "Home", to: "/" }, { label: "Custom modes" }]}
          />
        }
      />
      <div className="bg-surface-0 px-10 py-8">
        <div className="mx-auto max-w-3xl space-y-8">
          <section>
            <p className="text-sm text-text-muted">
              Describe the kind of call you take and the moves you want to be
              held accountable for. Nugget compiles a coaching rulebook from
              your description. Saved modes show up in the picker on the home
              screen.
            </p>
            <div className="mt-4 flex flex-wrap items-center gap-3">
              <Button
                size="md"
                variant="primary"
                onClick={openCreate}
                disabled={editorOpen}
              >
                + Create new mode
              </Button>
              <Button
                size="md"
                variant="outline"
                onClick={() => setSubscribeOpen(true)}
                disabled={editorOpen}
              >
                Subscribe from link
              </Button>
            </div>
          </section>

          {listError && (
            <div className="rounded-md border border-red-500/40 bg-red-500/10 px-4 py-3 text-xs text-red-300">
              {listError}
            </div>
          )}

          <section>
            <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
              Your modes
            </h2>
            {loaded && modes.length === 0 ? (
              <Card className="mt-3 px-6 py-8 text-center">
                <p className="text-sm text-text-muted">
                  You haven't created any modes yet.
                </p>
                <p className="mt-1 text-xs text-text-faint">
                  Click <span className="text-text-primary">Create new mode</span>{" "}
                  to start, or paste a share link from someone who has.
                </p>
              </Card>
            ) : (
              <div className="mt-3 space-y-3">
                {modes.map((m) => (
                  <div
                    key={m.id}
                    ref={(el) => {
                      if (el) cardRefs.current.set(m.id, el);
                      else cardRefs.current.delete(m.id);
                    }}
                    className="scroll-mt-24"
                  >
                    <ModeCard
                      mode={m}
                      onEdit={() => openEdit(m)}
                      onDelete={() => void handleDelete(m)}
                      onShare={() => setSharing(m)}
                      onDetach={() => void handleDetach(m)}
                      detaching={detachingId === m.id}
                      highlight={highlightedId === m.id}
                    />
                  </div>
                ))}
              </div>
            )}
          </section>

          <section>
            <h2 className="text-xs uppercase tracking-[0.16em] text-text-faint">
              Built-in modes
            </h2>
            <p className="mt-1 text-xs text-text-faint">
              These ship with Nugget. They're hand-tuned by us and can't be edited or shared from here, but they show up in the picker on the home screen alongside your custom modes.
            </p>
            <div className="mt-3 space-y-3">
              {BUILTIN_MODES.map((m) => (
                <BuiltinModeCard key={m.label} info={m} />
              ))}
            </div>
          </section>

          {editor.kind !== "closed" && (
            <ModeEditor
              key={editor.kind === "edit" ? editor.mode.id : "create"}
              mode={editor.kind === "edit" ? editor.mode : null}
              onClose={closeEditor}
              onSaved={(saved) => {
                pendingScrollIdRef.current = saved.id;
                closeEditor();
                void refreshModes();
              }}
            />
          )}
        </div>
      </div>

      {sharing && (
        <ShareModeDialog
          open={true}
          mode={sharing}
          onClose={() => setSharing(null)}
          onChanged={() => void refreshModes()}
        />
      )}

      <SubscribeFromLinkDialog
        open={subscribeOpen}
        onClose={() => setSubscribeOpen(false)}
        onSubscribed={() => {
          setSubscribeOpen(false);
          void refreshModes();
        }}
      />
    </>
  );
}
