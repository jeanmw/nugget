import { describe, it, expect, afterEach } from "vitest";
import { render, screen, fireEvent, cleanup } from "@testing-library/react";
import ReportDigest from "./ReportDigest";
import type { ReportDigestModel } from "@/lib/reportDigest";

afterEach(cleanup);

function model(over: Partial<ReportDigestModel> = {}): ReportDigestModel {
  return {
    bigPicture: "You got real evidence but never tested willingness to pay.",
    wins: [
      {
        text: "You anchored on a real past incident.",
        quote: "we lost two days in March",
        detail: ["This was your best moment.", "It grounded the pain in fact."],
      },
    ],
    improvements: [
      {
        text: "You took a hypothetical as proof.",
        quote: "we'd definitely pay for that",
        detail: ["Future-tense promises are not evidence."],
      },
    ],
    askNextTime: [
      "Walk me through the last time this broke.",
      "Who else had to sign off?",
    ],
    ...over,
  };
}

describe("ReportDigest", () => {
  it("renders the big picture takeaway", () => {
    render(<ReportDigest digest={model()} />);
    expect(
      screen.getByText(
        "You got real evidence but never tested willingness to pay.",
      ),
    ).toBeInTheDocument();
  });

  it("renders win and improvement bullets with their quotes", () => {
    render(<ReportDigest digest={model()} />);
    expect(
      screen.getByText("You anchored on a real past incident."),
    ).toBeInTheDocument();
    expect(screen.getByText(/we lost two days in March/)).toBeInTheDocument();
    expect(
      screen.getByText("You took a hypothetical as proof."),
    ).toBeInTheDocument();
  });

  it("hides commentary detail until the bullet is expanded", () => {
    render(<ReportDigest digest={model()} />);
    expect(screen.queryByText("This was your best moment.")).toBeNull();

    fireEvent.click(screen.getByText("You anchored on a real past incident."));

    expect(screen.getByText("This was your best moment.")).toBeInTheDocument();
    expect(screen.getByText("It grounded the pain in fact.")).toBeInTheDocument();
  });

  it("marks the first ask-next-time item as the place to start", () => {
    render(<ReportDigest digest={model()} />);
    const first = screen.getByText("Walk me through the last time this broke.");
    expect(first.closest("li")).toHaveTextContent("Start here");

    const second = screen.getByText("Who else had to sign off?");
    expect(second.closest("li")).not.toHaveTextContent("Start here");
  });

  it("omits a section heading when that section is empty", () => {
    render(<ReportDigest digest={model({ wins: [] })} />);
    expect(screen.queryByText(/What you did well/i)).toBeNull();
    expect(screen.getByText(/What to improve/i)).toBeInTheDocument();
  });

  it("renders nothing but the big picture when every list is empty", () => {
    render(
      <ReportDigest
        digest={model({ wins: [], improvements: [], askNextTime: [] })}
      />,
    );
    expect(screen.queryByText(/What to improve/i)).toBeNull();
    expect(screen.queryByText(/Ask next time/i)).toBeNull();
    expect(
      screen.getByText(
        "You got real evidence but never tested willingness to pay.",
      ),
    ).toBeInTheDocument();
  });

  it("does not render a detail toggle for a bullet with no commentary", () => {
    render(
      <ReportDigest
        digest={model({
          wins: [{ text: "Clean win.", quote: "q", detail: [] }],
        })}
      />,
    );
    const bullet = screen.getByText("Clean win.");
    expect(bullet.tagName).not.toBe("BUTTON");
  });
});
