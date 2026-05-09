import { useEffect, useState } from "react";
import { Routes, Route, useLocation } from "react-router-dom";
import Home from "./routes/Home";
import Onboarding from "./routes/Onboarding";
import Plan from "./routes/Plan";
import Sessions from "./routes/Sessions";
import Settings from "./routes/Settings";
import Audit from "./routes/Audit";
import Legal from "./routes/Legal";
import Reports from "./routes/Reports";
import AppShell from "./components/AppShell";
import PillWindow from "./routes/PillWindow";
import LiveSession from "./routes/LiveSession";
import ReviewSession from "./routes/ReviewSession";
import MeetingDetectedToast from "./components/MeetingDetectedToast";
import TosAcceptanceGate from "./components/TosAcceptanceGate";
import ActivationGate from "./components/ActivationGate";
import { getActivationStatus, getSettings } from "./lib/ipc";
import { CURRENT_TOS_VERSION, CURRENT_PP_VERSION } from "./lib/legal";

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

export default function App(): JSX.Element {
  const location = useLocation();
  const { accepted, markAccepted } = useTosAccepted();
  const { activated, markActivated } = useActivated();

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

  // TOS comes first (legal consent before access). Activation gates
  // the actual product surface.
  if (!accepted) {
    return <TosAcceptanceGate onAccepted={markAccepted} />;
  }

  if (!activated) {
    return <ActivationGate onActivated={markActivated} />;
  }

  const inSession =
    location.pathname.startsWith("/session/") &&
    (location.search.includes("sid=") || location.search.includes("file="));
  const showDetector = !inSession;

  return (
    <>
      <Routes>
        <Route element={<AppShell />}>
          <Route path="/" element={<Home />} />
          <Route path="/onboarding" element={<Onboarding />} />
          <Route path="/plan" element={<Plan />} />
          <Route path="/plan/:id" element={<Plan />} />
          <Route path="/sessions" element={<Sessions />} />
          <Route path="/session/:id" element={<SessionRouter />} />
          <Route path="/settings" element={<Settings />} />
          <Route path="/audit/:id" element={<Audit />} />
          <Route path="/reports" element={<Reports />} />
          <Route path="/legal" element={<Legal />} />
        </Route>
        <Route path="/pill" element={<PillWindow />} />
      </Routes>
      {showDetector && <MeetingDetectedToast />}
      {/* UpdateBanner is mounted at the top of AppShell so it flows
          above the nav rather than overlaying it. The pill window and
          pre-activation gates don't render AppShell, which is fine —
          they don't need the banner. */}
    </>
  );
}
