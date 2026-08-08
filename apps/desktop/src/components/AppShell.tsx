import { Link, NavLink, Outlet, useLocation, useNavigate } from "react-router-dom";
import { useShortcut } from "@/lib/useShortcut";
import Button from "@/components/Button";
import UpdateBanner from "@/components/UpdateBanner";
import GoogleCalendarConnectBanner from "@/components/GoogleCalendarConnectBanner";
import SessionBar from "@/components/SessionBar";

const NAV_ITEMS: { to: string; label: string }[] = [
  { to: "/sessions", label: "Calls" },
  { to: "/trends", label: "Patterns" },
  { to: "/modes", label: "Modes" },
  { to: "/settings", label: "Settings" },
  { to: "/legal", label: "Help" },
];

/**
 * App-wide chrome: persistent top nav with the brand + nav items, sitting
 * below the macOS title bar (we keep `decorations: true` in tauri.conf).
 * Hosts gated app routes via <Outlet>. Pill window and gate screens
 * remain shell-less.
 */
export default function AppShell(): JSX.Element {
  const navigate = useNavigate();
  const { pathname, search } = useLocation();

  useShortcut("cmd+,", () => navigate("/settings"));
  useShortcut("cmd+/", () => navigate("/legal"));

  // Suppress the global nav while a live recording is in progress so the
  // call view stays focused. LiveSession navigates to `/session/:id`
  // (review) on stop, which doesn't carry sid/file, so the nav reappears
  // automatically once recording ends.
  const inLiveSession =
    pathname.startsWith("/session/") &&
    (search.includes("sid=") || search.includes("file="));

  return (
    <div className="flex min-h-screen flex-col bg-surface-0">
      {/* Update banner sits above the nav and flows in the document so
          it pushes the nav + page content down rather than overlaying
          them — the user can keep navigating + recording while the
          nudge is visible. Banner self-renders null when no update is
          pending, so this row collapses to zero height the rest of the
          time. */}
      <UpdateBanner />
      {/* Persistent recording indicator — self-renders null when no call is
          live (or in compact coaching mode, where the pill covers this).
          Suppressed on the live-call route itself: LiveSession already has
          its own timer + stop control, so stacking this on top would just
          be duplicate chrome. Every other route keeps it visible so
          navigating away from the call never hides that it's still
          recording. */}
      {!inLiveSession && <SessionBar />}
      {/* Google Calendar connect nudge — self-renders null unless the
          integration is disconnected and undismissed. Suppressed during a
          live recording so it never intrudes on the call view. */}
      {!inLiveSession && <GoogleCalendarConnectBanner />}
      {!inLiveSession && (
        <nav className="sticky top-0 z-40 border-b border-border-subtle bg-surface-0/85 backdrop-blur">
          <div className="mx-auto flex max-w-6xl items-center gap-6 px-8 py-3">
            <Link
              to="/"
              className="font-display text-xl font-bold tracking-[-0.02em] text-brand"
              aria-label="Nugget home"
            >
              nugget
            </Link>
            <ul className="flex flex-1 items-center gap-1">
              {NAV_ITEMS.map((item) => (
                <li key={item.to}>
                  <NavLink
                    to={item.to}
                    className={({ isActive }) =>
                      `inline-flex h-8 items-center rounded-md px-3 text-sm font-medium transition-colors ${
                        isActive
                          ? "bg-surface-2 text-text-primary"
                          : "text-text-muted hover:bg-surface-1 hover:text-text-primary"
                      }`
                    }
                  >
                    {item.label}
                  </NavLink>
                </li>
              ))}
            </ul>
            <Button
              size="sm"
              variant="primary"
              onClick={() => navigate("/?pick=1")}
            >
              New call
            </Button>
          </div>
        </nav>
      )}
      <main className="flex-1">
        <Outlet />
      </main>
    </div>
  );
}
