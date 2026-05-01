import { useEffect, useState } from "react";
import { Routes, Route, useLocation } from "react-router-dom";
import Home from "./routes/Home";
import Onboarding from "./routes/Onboarding";
import Plan from "./routes/Plan";
import Session from "./routes/Session";
import Sessions from "./routes/Sessions";
import Settings from "./routes/Settings";
import Audit from "./routes/Audit";
import Legal from "./routes/Legal";
import PillWindow from "./routes/PillWindow";
import MeetingDetectedToast from "./components/MeetingDetectedToast";
import UpdateBanner from "./components/UpdateBanner";
import TosAcceptanceGate from "./components/TosAcceptanceGate";
import { getSettings } from "./lib/ipc";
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

export default function App(): JSX.Element {
  const location = useLocation();
  const { accepted, markAccepted } = useTosAccepted();

  const isPill = location.pathname === "/pill";

  // The pill window is a separate Tauri window that should never show
  // the TOS gate — it only renders when a session is already active.
  if (isPill) {
    return <PillWindow />;
  }

  // Still loading settings — show nothing to avoid flash.
  if (accepted === null) {
    return <div className="min-h-screen bg-surface-0" />;
  }

  if (!accepted) {
    return <TosAcceptanceGate onAccepted={markAccepted} />;
  }

  const inSession =
    location.pathname.startsWith("/session/") &&
    (location.search.includes("sid=") || location.search.includes("file="));
  const showDetector = !inSession;

  return (
    <>
      <Routes>
        <Route path="/" element={<Home />} />
        <Route path="/onboarding" element={<Onboarding />} />
        <Route path="/plan" element={<Plan />} />
        <Route path="/plan/:id" element={<Plan />} />
        <Route path="/sessions" element={<Sessions />} />
        <Route path="/session/:id" element={<Session />} />
        <Route path="/settings" element={<Settings />} />
        <Route path="/audit/:id" element={<Audit />} />
        <Route path="/legal" element={<Legal />} />
        <Route path="/pill" element={<PillWindow />} />
      </Routes>
      {showDetector && <MeetingDetectedToast />}
      {!isPill && <UpdateBanner />}
    </>
  );
}
