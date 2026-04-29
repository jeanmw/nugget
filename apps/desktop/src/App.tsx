import { Routes, Route, useLocation } from "react-router-dom";
import Home from "./routes/Home";
import Onboarding from "./routes/Onboarding";
import Plan from "./routes/Plan";
import Session from "./routes/Session";
import Sessions from "./routes/Sessions";
import Settings from "./routes/Settings";
import Audit from "./routes/Audit";
import PillWindow from "./routes/PillWindow";
import MeetingDetectedToast from "./components/MeetingDetectedToast";
import MetricsDisclosure from "./components/MetricsDisclosure";
import UpdateBanner from "./components/UpdateBanner";

export default function App(): JSX.Element {
  const location = useLocation();
  // Don't show the meeting-detected toast on the pill window (it has its
  // own isolated purpose) or inside a live/file session (already recording).
  const inSession =
    location.pathname.startsWith("/session/") &&
    (location.search.includes("sid=") || location.search.includes("file="));
  const isPill = location.pathname === "/pill";
  const showDetector = !inSession && !isPill;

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
        <Route path="/pill" element={<PillWindow />} />
      </Routes>
      {showDetector && <MeetingDetectedToast />}
      {!isPill && <MetricsDisclosure />}
      {!isPill && <UpdateBanner />}
    </>
  );
}
