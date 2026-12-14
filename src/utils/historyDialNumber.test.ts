import { describe, expect, it } from "vitest";
import { formatHistoryDialCandidate } from "./historyDialNumber";

describe("formatHistoryDialCandidate", () => {
  it("trims a dial candidate without applying provider-specific rewrites", () => {
    expect(formatHistoryDialCandidate("  +12025550123  ")).toBe("+12025550123");
    expect(formatHistoryDialCandidate(" 1234 ")).toBe("1234");
  });
});
