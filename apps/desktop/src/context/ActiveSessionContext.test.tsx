import { describe, it, expect, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import { ActiveSessionProvider, useActiveSession } from "./ActiveSessionContext";

vi.mock("../lib/ipc", () => ({
  getActiveSession: vi.fn().mockResolvedValue({
    session_id: "sid-9",
    mode: "discovery",
    started_at: "2026-07-07T00:00:00Z",
    paused: false,
  }),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

function Probe(): JSX.Element {
  return <div>{useActiveSession().active?.session_id ?? "none"}</div>;
}

describe("ActiveSessionProvider", () => {
  it("hydrates active session on mount", async () => {
    render(
      <ActiveSessionProvider>
        <Probe />
      </ActiveSessionProvider>,
    );
    await waitFor(() => expect(screen.getByText("sid-9")).toBeInTheDocument());
  });
});
