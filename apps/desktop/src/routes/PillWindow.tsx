import { useEffect } from "react";
import Pill from "@/components/Pill";
import { useSessionStore } from "@/state/sessionStore";

export default function PillWindow(): JSX.Element {
  const activeNudge = useSessionStore((s) => s.activeNudge);
  const elapsedSec = useSessionStore((s) => s.elapsedSec);
  const current = useSessionStore((s) => s.current);

  useEffect(() => {
    document.body.classList.add("pill-window");
    return () => document.body.classList.remove("pill-window");
  }, []);

  return (
    <div className="flex h-screen w-screen items-center justify-center bg-transparent">
      <Pill
        recording={current?.status === "recording"}
        elapsedSec={elapsedSec}
        nudge={activeNudge}
      />
    </div>
  );
}
