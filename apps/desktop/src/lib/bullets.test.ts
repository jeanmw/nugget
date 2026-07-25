import { describe, it, expect } from "vitest";
import { toBullets } from "./bullets";

describe("toBullets", () => {
  it("returns an empty list for blank input", () => {
    expect(toBullets("")).toEqual([]);
    expect(toBullets("   \n  ")).toEqual([]);
  });

  it("strips markers from a markdown bullet list", () => {
    const raw = "- You spoke 19% of the time.\n- You never asked about budget.";
    expect(toBullets(raw)).toEqual([
      "You spoke 19% of the time.",
      "You never asked about budget.",
    ]);
  });

  it("accepts asterisk and bullet-character markers", () => {
    expect(toBullets("* first\n• second")).toEqual(["first", "second"]);
  });

  it("splits unmarked prose into one bullet per sentence", () => {
    const prose =
      "This was your best moment. You pushed back to find the sharpest pain. It helped the team land on a concrete start.";
    expect(toBullets(prose)).toEqual([
      "This was your best moment.",
      "You pushed back to find the sharpest pain.",
      "It helped the team land on a concrete start.",
    ]);
  });

  it("keeps a single unmarked sentence as one bullet", () => {
    expect(toBullets("You accepted a hypothetical.")).toEqual([
      "You accepted a hypothetical.",
    ]);
  });

  it("does not split on a period inside a quoted fix", () => {
    const prose =
      "The fix is one sentence: 'we built X for customer Y, and it cut Z by 40%.'";
    expect(toBullets(prose)).toEqual([prose]);
  });

  it("ignores blank lines between markdown bullets", () => {
    expect(toBullets("- one\n\n- two\n")).toEqual(["one", "two"]);
  });
});
