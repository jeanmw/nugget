import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { render, screen, fireEvent, cleanup, waitFor } from "@testing-library/react";
import AskBar from "./AskBar";
import type { SessionAskRow } from "@/lib/types";

afterEach(cleanup);
beforeEach(() => window.localStorage.clear());

function ask(over: Partial<SessionAskRow> = {}): SessionAskRow {
  return {
    id: 1,
    question: "What did she say about pricing?",
    answer: "She quoted $40k.",
    provider: "anthropic",
    model: "claude",
    createdAt: "2026-07-24T10:00:00Z",
    ...over,
  };
}

const ENDED_AT = "2026-07-24T11:00:00Z";

describe("AskBar", () => {
  it("shows the ask input while collapsed", () => {
    render(<AskBar sessionId="s1" asks={[]} onAsk={vi.fn()} />);
    expect(screen.getByPlaceholderText(/Ask about this call/i)).toBeInTheDocument();
  });

  it("hides the ask history until expanded", () => {
    render(
      <AskBar sessionId="s1" asks={[ask()]} onAsk={vi.fn()} endedAt={ENDED_AT} />,
    );
    expect(screen.queryByText("She quoted $40k.")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: /show ask history/i }));

    expect(screen.getByText("She quoted $40k.")).toBeInTheDocument();
  });

  it("labels an ask made before the call ended as during the call", () => {
    render(
      <AskBar
        sessionId="s1"
        asks={[ask({ createdAt: "2026-07-24T10:00:00Z" })]}
        onAsk={vi.fn()}
        endedAt={ENDED_AT}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /show ask history/i }));
    expect(screen.getByText(/During call/i)).toBeInTheDocument();
  });

  it("labels an ask made after the call ended as after the call", () => {
    render(
      <AskBar
        sessionId="s1"
        asks={[ask({ createdAt: "2026-07-24T12:00:00Z" })]}
        onAsk={vi.fn()}
        endedAt={ENDED_AT}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /show ask history/i }));
    expect(screen.getByText(/After call/i)).toBeInTheDocument();
  });

  it("treats every ask as during the call while the session is still live", () => {
    render(
      <AskBar
        sessionId="s1"
        asks={[ask({ createdAt: "2026-07-24T12:00:00Z" })]}
        onAsk={vi.fn()}
        endedAt={null}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /show ask history/i }));
    expect(screen.getByText(/During call/i)).toBeInTheDocument();
    expect(screen.queryByText(/After call/i)).toBeNull();
  });

  it("submits the question and clears the input", async () => {
    const onAsk = vi.fn().mockResolvedValue(undefined);
    render(<AskBar sessionId="s1" asks={[]} onAsk={onAsk} />);

    const input = screen.getByPlaceholderText(/Ask about this call/i);
    fireEvent.change(input, { target: { value: "why did it stall?" } });
    fireEvent.submit(input.closest("form")!);

    await waitFor(() => expect(onAsk).toHaveBeenCalledWith("why did it stall?"));
    await waitFor(() => expect(input).toHaveValue(""));
  });

  it("does not submit an empty question", () => {
    const onAsk = vi.fn();
    render(<AskBar sessionId="s1" asks={[]} onAsk={onAsk} />);
    const input = screen.getByPlaceholderText(/Ask about this call/i);
    fireEvent.submit(input.closest("form")!);
    expect(onAsk).not.toHaveBeenCalled();
  });

  it("restores the question when the ask fails, so it can be retried", async () => {
    const onAsk = vi.fn().mockRejectedValue(new Error("offline"));
    render(<AskBar sessionId="s1" asks={[]} onAsk={onAsk} />);

    const input = screen.getByPlaceholderText(/Ask about this call/i);
    fireEvent.change(input, { target: { value: "why did it stall?" } });
    fireEvent.submit(input.closest("form")!);

    await waitFor(() => expect(input).toHaveValue("why did it stall?"));
    expect(screen.getByText(/offline/)).toBeInTheDocument();
  });

  it("disables asking when there is no session", () => {
    render(<AskBar sessionId={null} asks={[]} onAsk={vi.fn()} />);
    expect(screen.getByPlaceholderText(/Start or open a session/i)).toBeDisabled();
  });

  it("remembers the expanded state across mounts", () => {
    const { unmount } = render(
      <AskBar sessionId="s1" asks={[ask()]} onAsk={vi.fn()} />,
    );
    fireEvent.click(screen.getByRole("button", { name: /show ask history/i }));
    unmount();

    render(<AskBar sessionId="s1" asks={[ask()]} onAsk={vi.fn()} />);
    expect(screen.getByText("She quoted $40k.")).toBeInTheDocument();
  });

  it("expands and focuses the input when the focus signal fires", () => {
    // The pill's "ask" action emits coaching:focus_ask from another window;
    // the host bumps this counter to land the user in the input.
    const { rerender } = render(
      <AskBar sessionId="s1" asks={[ask()]} onAsk={vi.fn()} focusSignal={0} />,
    );
    expect(screen.queryByText("She quoted $40k.")).toBeNull();

    rerender(
      <AskBar sessionId="s1" asks={[ask()]} onAsk={vi.fn()} focusSignal={1} />,
    );

    expect(screen.getByText("She quoted $40k.")).toBeInTheDocument();
    expect(screen.getByPlaceholderText(/Ask about this call/i)).toHaveFocus();
  });

  it("pins a live guidance card above the input", () => {
    render(
      <AskBar
        sessionId="s1"
        asks={[]}
        onAsk={vi.fn()}
        pinned={{ id: 7, emoji: "💡", text: "Ask what they pay today." }}
      />,
    );
    expect(screen.getByText("Ask what they pay today.")).toBeInTheDocument();
  });

  it("dismisses the pinned guidance card", () => {
    const onDismissPinned = vi.fn();
    render(
      <AskBar
        sessionId="s1"
        asks={[]}
        onAsk={vi.fn()}
        pinned={{ id: 7, emoji: "💡", text: "Ask what they pay today." }}
        onDismissPinned={onDismissPinned}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /dismiss guidance/i }));
    expect(onDismissPinned).toHaveBeenCalledWith(7);
  });
});
