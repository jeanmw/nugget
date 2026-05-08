import { Link, NavLink, Outlet, useLocation, useNavigate } from "react-router-dom";
import { useShortcut } from "@/lib/useShortcut";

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
            <ul className="flex items-center gap-1">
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
          </div>
        </nav>
      )}
      <main className="flex-1">
        <Outlet />
      </main>
    </div>
  );
}
