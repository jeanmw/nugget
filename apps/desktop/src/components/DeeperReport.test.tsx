import { describe, it, expect, afterEach } from "vitest";
import { render, screen, cleanup } from "@testing-library/react";
import DiscoveryReport from "./DiscoveryReport";
import SalesReport from "./SalesReport";
import FundraisingReport from "./FundraisingReport";
import CustomReport from "./CustomReport";
import FlexReport from "./FlexReport";
import {
  customAudit,
  discoveryAudit,
  flexAudit,
  fundraisingAudit,
  salesAudit,
} from "@/test/auditFixtures";

afterEach(cleanup);

/** The five per-mode bodies are the collapsed "Deeper report". The digest
 *  above them owns the headline, the win/miss highlights and the
 *  next-questions list, so a body that still rendered those would print the
 *  report twice — which is the wall-of-text problem this format replaces. */
describe("deeper report bodies", () => {
  describe("discovery", () => {
    it("keeps the scorecard", () => {
      render(<DiscoveryReport audit={discoveryAudit()} />);
      expect(screen.getByText(/Specificity/i)).toBeInTheDocument();
    });

    it("keeps the summary bullets", () => {
      render(<DiscoveryReport audit={discoveryAudit()} />);
      expect(screen.getByText("You never asked about budget.")).toBeInTheDocument();
    });

    it("keeps missed follow-ups", () => {
      render(<DiscoveryReport audit={discoveryAudit()} />);
      expect(screen.getByText("What do you pay today?")).toBeInTheDocument();
    });

    it("does not repeat the headline the digest owns", () => {
      render(<DiscoveryReport audit={discoveryAudit()} />);
      expect(
        screen.queryByText(
          "You got real evidence but never tested willingness to pay.",
        ),
      ).toBeNull();
    });

    it("does not repeat the highlights the digest owns", () => {
      render(<DiscoveryReport audit={discoveryAudit()} />);
      expect(screen.queryByText(/we lost two days in March/)).toBeNull();
    });

    it("does not repeat ask-next-time", () => {
      render(<DiscoveryReport audit={discoveryAudit()} />);
      expect(
        screen.queryByText(/Walk me through the last time this broke/),
      ).toBeNull();
    });
  });

  describe("sales", () => {
    it("keeps the MEDDPICC grid", () => {
      render(<SalesReport audit={salesAudit()} />);
      expect(screen.getAllByText(/Economic Buyer/i).length).toBeGreaterThan(0);
    });

    it("does not repeat the headline or highlights", () => {
      render(<SalesReport audit={salesAudit()} />);
      expect(screen.queryByText("You demoed before you qualified.")).toBeNull();
      expect(screen.queryByText(/we lost two days in March/)).toBeNull();
    });
  });

  describe("fundraising", () => {
    it("keeps the investor read", () => {
      render(<FundraisingReport audit={fundraisingAudit()} />);
      expect(
        screen.getByText(/Soft pass without a clear no/),
      ).toBeInTheDocument();
    });

    it("does not repeat the headline or highlights", () => {
      render(<FundraisingReport audit={fundraisingAudit()} />);
      expect(screen.queryByText("You never named the wedge.")).toBeNull();
      expect(screen.queryByText(/we lost two days in March/)).toBeNull();
    });
  });

  describe("custom", () => {
    it("cards only the rules that actually arose", () => {
      render(<CustomReport audit={customAudit()} />);
      expect(screen.getByText("Insight handwave")).toBeInTheDocument();
      expect(screen.queryByText("TAM on a slide")).toBeNull();
    });

    it("accounts for the rules that did not come up in one line", () => {
      const { container } = render(<CustomReport audit={customAudit()} />);
      // Curly apostrophe, and the count sits in its own text node.
      expect(container.textContent).toMatch(/2 rules didn.t come up/i);
    });

    it("does not repeat the headline or highlights", () => {
      render(<CustomReport audit={customAudit()} />);
      expect(
        screen.queryByText("You let your co-founder carry the room."),
      ).toBeNull();
      expect(screen.queryByText(/we lost two days in March/)).toBeNull();
    });
  });

  describe("flex", () => {
    it("keeps the vitals", () => {
      render(<FlexReport audit={flexAudit()} />);
      expect(screen.getByText(/Talk ratio/i)).toBeInTheDocument();
    });

    it("keeps open loops", () => {
      render(<FlexReport audit={flexAudit()} />);
      expect(screen.getByText("pricing follow-up")).toBeInTheDocument();
    });

    it("keeps neutral observations, which the digest excludes", () => {
      render(<FlexReport audit={flexAudit()} />);
      expect(screen.getByText(/The call ran long/)).toBeInTheDocument();
    });

    it("does not repeat the win and miss observations the digest owns", () => {
      render(<FlexReport audit={flexAudit()} />);
      expect(
        screen.queryByText(/You turned a fuzzy thread into a concrete tactic/),
      ).toBeNull();
      expect(
        screen.queryByText(/You ceded the strategic framing/),
      ).toBeNull();
    });

    it("renders no numeric grade", () => {
      const { container } = render(<FlexReport audit={flexAudit()} />);
      expect(container.textContent).not.toMatch(/score/i);
    });
  });
});
