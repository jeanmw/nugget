import { useState } from "react";
import { Link, NavLink, Outlet, useLocation, useNavigate } from "react-router-dom";
import { useShortcut } from "@/lib/useShortcut";
import { startLiveSession } from "@/lib/ipc";
import Button from "@/components/Button";
import UpdateBanner from "@/components/UpdateBanner";

const NAV_ITEMS: { to: string; label: string }[] = [
  { to: "/sessions", label: "Calls" },
  { to: "/reports", label: "Reports" },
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
  const [starting, setStarting] = useState(false);

  useShortcut("cmd+,", () => navigate("/settings"));
  useShortcut("cmd+/", () => navigate("/legal"));

  async function handleStartCall(): Promise<void> {
    if (starting) return;
    setStarting(true);
    try {
      const sid = await startLiveSession();
      navigate(`/session/live?sid=${encodeURIComponent(sid)}`);
    } catch (e) {
      // Most common failure is missing API keys; Home renders the
      // explanatory warning, so route the user there rather than
      // showing a half-helpful toast in the nav.
      console.error("Failed to start live session from nav:", e);
      navigate("/");
    } finally {
      setStarting(false);
    }
  }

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
              disabled={starting}
              onClick={() => void handleStartCall()}
            >
              {starting ? "Starting…" : "New call"}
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
