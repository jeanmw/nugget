import { describe, it, expect } from "vitest";
import { formatTimestamp } from "./format";

describe("formatTimestamp", () => {
  it("renders m:ss under an hour", () => {
    expect(formatTimestamp(0)).toBe("0:00");
    expect(formatTimestamp(5)).toBe("0:05");
    expect(formatTimestamp(65)).toBe("1:05");
    expect(formatTimestamp(754)).toBe("12:34");
    expect(formatTimestamp(3599)).toBe("59:59");
  });

  it("renders h:mm:ss from an hour up", () => {
    expect(formatTimestamp(3600)).toBe("1:00:00");
    expect(formatTimestamp(3723)).toBe("1:02:03");
  });

  it("floors fractional transcript seconds", () => {
    expect(formatTimestamp(12.94)).toBe("0:12");
  });

  it("clamps negatives to 0:00 rather than rendering garbage", () => {
    expect(formatTimestamp(-3)).toBe("0:00");
  });
});
