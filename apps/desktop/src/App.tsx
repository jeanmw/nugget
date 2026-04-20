import { Routes, Route } from "react-router-dom";
import Home from "./routes/Home";
import Onboarding from "./routes/Onboarding";
import Session from "./routes/Session";
import Sessions from "./routes/Sessions";
import Settings from "./routes/Settings";
import Audit from "./routes/Audit";
import PillWindow from "./routes/PillWindow";

export default function App(): JSX.Element {
  return (
    <Routes>
      <Route path="/" element={<Home />} />
      <Route path="/onboarding" element={<Onboarding />} />
      <Route path="/sessions" element={<Sessions />} />
      <Route path="/session/:id" element={<Session />} />
      <Route path="/settings" element={<Settings />} />
      <Route path="/audit/:id" element={<Audit />} />
      <Route path="/pill" element={<PillWindow />} />
    </Routes>
  );
}
