import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import Practice from "./Practice";

vi.mock("@/lib/ipc", () => ({
  compilePracticePersona: () => Promise.resolve(null),
  deletePracticePersona: () => Promise.resolve(),
  getPracticeDefaultArm: () => Promise.resolve(true),
  getSettings: () => Promise.resolve({}),
  listCustomModes: () => Promise.resolve([]),
  listDeletedPracticePersonas: () => Promise.resolve([]),
  listPracticeArchetypes: () => Promise.resolve([]),
  listPracticePersonas: () => Promise.resolve([]),
  recordPracticeCreateModeClicked: () => Promise.resolve(),
  restorePracticePersona: () => Promise.resolve(),
  savePracticePersona: () => Promise.resolve(),
  startPracticeSession: () => Promise.resolve("sid-1"),
  updatePracticePersona: () => Promise.resolve(),
  updateSettings: () => Promise.resolve(),
}));

describe("Practice mode chips", () => {
  // RTL's auto-cleanup registers via a global `afterEach`, which this repo's
  // vitest config doesn't enable (no `globals: true`), so without this each
  // `render()` in this file piles onto the previous one's DOM, and multiple
  // tests querying the same text then collide.
  afterEach(() => {
    cleanup();
  });

  it("offers the three curated builtins and no Auto-detect", async () => {
    render(
      <MemoryRouter>
        <Practice />
      </MemoryRouter>,
    );
    expect(await screen.findByText("Discovery")).toBeTruthy();
    expect(screen.getByText("Sales")).toBeTruthy();
    expect(screen.getByText("Fundraising")).toBeTruthy();
    expect(screen.queryByText("Auto-detect")).toBeNull();
  });

  it("offers a way to build a custom mode", async () => {
    render(
      <MemoryRouter>
        <Practice />
      </MemoryRouter>,
    );
    expect(await screen.findByText("Build your own")).toBeTruthy();
  });
});
