import { useEffect, useState } from "react";
import { Navigate, Routes, Route, useLocation } from "react-router-dom";
import Home from "./routes/Home";
import Onboarding, { ONBOARDING_FLAG_KEY } from "./routes/Onboarding";
import Plan from "./routes/Plan";
import Practice from "./routes/Practice";
import Sessions from "./routes/Sessions";
import Trends from "./routes/Trends";
import Settings from "./routes/Settings";
import Modes from "./routes/Modes";
import Audit from "./routes/Audit";
import Legal from "./routes/Legal";
import AppShell from "./components/AppShell";
import PillWindow from "./routes/PillWindow";
import LiveSession from "./routes/LiveSession";
import ReviewSession from "./routes/ReviewSession";
import MeetingDetectedToast from "./components/MeetingDetectedToast";
import CalendarReminderToast from "./components/CalendarReminderToast";
import OrphanRecoveryPrompt from "./components/OrphanRecoveryPrompt";
import TosAcceptanceGate from "./components/TosAcceptanceGate";
import ActivationGate from "./components/ActivationGate";
import WelcomeGate, { WELCOME_FLAG_KEY } from "./components/WelcomeGate";
import { getActivationStatus, getSettings } from "./lib/ipc";
import { CURRENT_TOS_VERSION, CURRENT_PP_VERSION } from "./lib/legal";
import { ActiveSessionProvider } from "./context/ActiveSessionContext";

function useTosAccepted(): {
  accepted: boolean | null;
  markAccepted: () => void;
} {
  const [accepted, setAccepted] = useState<boolean | null>(null);

  useEffect(() => {
    getSettings()
      .then((raw) => {
        const legal = (
          raw as {
            legal?: {
              tos_accepted_version?: string | null;
              pp_accepted_version?: string | null;
            };
          }
        ).legal;
        const tosOk = legal?.tos_accepted_version === CURRENT_TOS_VERSION;
        const ppOk = legal?.pp_accepted_version === CURRENT_PP_VERSION;
        setAccepted(tosOk && ppOk);
      })
      .catch(() => {
        setAccepted(false);
      });
  }, []);

  return {
    accepted,
    markAccepted: () => setAccepted(true),
  };
}

function useActivated(): {
  activated: boolean | null;
  markActivated: () => void;
} {
  const [activated, setActivated] = useState<boolean | null>(null);

  useEffect(() => {
    getActivationStatus()
      .then((s) => setActivated(s.activated))
      .catch(() => setActivated(false));
  }, []);

  return {
    activated,
    markActivated: () => setActivated(true),
  };
}

/** Route guard: branches /session/:id to LiveSession when the URL carries
 *  a live `?sid=` or file-replay `?file=` query param, ReviewSession
 *  otherwise. Keeps a single canonical URL space for callers that don't
 *  need to know the mode. */
function SessionRouter(): JSX.Element {
  const { search } = useLocation();
  const isLive = search.includes("sid=") || search.includes("file=");
  return isLive ? <LiveSession /> : <ReviewSession />;
}

/** True when the user has finished the onboarding flow at least once.
 *  Falsy on a fresh install — App auto-routes to `/onboarding` in that
 *  case (after activation has been completed). Reading localStorage at
 *  render is fine here: this only runs after the activation gate has
 *  cleared, so we're already deep in the app shell. */
function hasSeenOnboarding(): boolean {
  try {
    return window.localStorage.getItem(ONBOARDING_FLAG_KEY) !== null;
  } catch {
    // localStorage unavailable — treat as "seen" so we don't trap the
    // user in a loop they can't escape.
    return true;
  }
}

/** True when the user has clicked past the WelcomeGate at least once.
 *  Falsy on a fresh install — App shows WelcomeGate before the TOS gate
 *  so the first thing users see is value framing, not a legal modal. */
function hasSeenWelcome(): boolean {
  try {
    return window.localStorage.getItem(WELCOME_FLAG_KEY) !== null;
  } catch {
    return true;
  }
}

export default function App(): JSX.Element {
  const location = useLocation();
  const { accepted, markAccepted } = useTosAccepted();
  const { activated, markActivated } = useActivated();
  const [welcomeSeen, setWelcomeSeen] = useState<boolean>(hasSeenWelcome);

  const isPill = location.pathname === "/pill";

  // The pill window is a separate Tauri window that should never show
  // the TOS or activation gate — it only renders when a session is
  // already active in the main window.
  if (isPill) {
    return <PillWindow />;
  }

  // Still loading either gate — show nothing to avoid flash.
  if (accepted === null || activated === null) {
    return <div className="min-h-screen bg-surface-0" />;
  }

  // Welcome screen comes first — value framing before any legal/login
  // friction. Once dismissed, the flag persists; subsequent launches go
  // straight to TOS (or past it if already accepted).
  if (!welcomeSeen) {
    return <WelcomeGate onContinue={() => setWelcomeSeen(true)} />;
  }

  // TOS comes second (legal consent before access). Activation gates
  // the actual product surface.
  if (!accepted) {
    return <TosAcceptanceGate onAccepted={markAccepted} />;
  }

  if (!activated) {
    return <ActivationGate onActivated={markActivated} />;
  }

  // First-launch onboarding: post-activation, if the user has never
  // finished the onboarding flow, route them through it. They can also
  // re-enter it manually at /onboarding; the flag suppresses auto-
  // routing on subsequent launches.
  if (!hasSeenOnboarding() && location.pathname !== "/onboarding") {
    return <Navigate to="/onboarding" replace />;
  }

  const inSession =
    location.pathname.startsWith("/session/") &&
    (location.search.includes("sid=") || location.search.includes("file="));
  const showDetector = !inSession;

  // ActiveSessionProvider wraps everything below the pill early-return
  // (above) and above the router's routes, so any layout/bar consuming
  // useActiveSession has it available regardless of the current route.
  // The pill window returns earlier and never mounts this provider.
  return (
    <ActiveSessionProvider>
      <Routes>
        {/* Onboarding renders without the AppShell — it's a focused
            first-launch flow with no sidebar / nav chrome. */}
        <Route path="/onboarding" element={<Onboarding />} />
        <Route element={<AppShell />}>
          <Route path="/" element={<Home />} />
          <Route path="/plan" element={<Plan />} />
          <Route path="/plan/:id" element={<Plan />} />
          <Route path="/practice" element={<Practice />} />
          <Route path="/sessions" element={<Sessions />} />
          <Route path="/trends" element={<Trends />} />
          <Route path="/session/:id" element={<SessionRouter />} />
          <Route path="/settings" element={<Settings />} />
          <Route path="/modes" element={<Modes />} />
          <Route path="/audit/:id" element={<Audit />} />
          <Route path="/legal" element={<Legal />} />
        </Route>
        <Route path="/pill" element={<PillWindow />} />
      </Routes>
      {showDetector && <MeetingDetectedToast />}
      {showDetector && <CalendarReminderToast />}
      {/* Orphan recovery is a one-shot startup scan (see the component),
          not a live detector — mounted unconditionally (not gated on
          showDetector) so it still fires if the user deep-links straight
          into /session/:id on a fresh launch. In practice an orphan can't
          coexist with an already-active session, so this never fights
          with LiveSession for the screen. */}
      <OrphanRecoveryPrompt />
      {/* UpdateBanner is mounted at the top of AppShell so it flows
          above the nav rather than overlaying it. The pill window and
          pre-activation gates don't render AppShell, which is fine —
          they don't need the banner. */}
    </ActiveSessionProvider>
  );
}
