import { describe, expect, it } from "vitest";
import { isAutoAnswerEnabled, nextAutoAnswerMode } from "./autoAnswer";

describe("auto-answer UI state", () => {
  it("treats only always as enabled", () => {
    expect(isAutoAnswerEnabled("always")).toBe(true);
    expect(isAutoAnswerEnabled("off")).toBe(false);
    expect(isAutoAnswerEnabled("button")).toBe(false);
    expect(isAutoAnswerEnabled(undefined)).toBe(false);
  });

  it("requires an explicit user click before enabling auto-answer", () => {
    expect(nextAutoAnswerMode("off")).toBe("always");
    expect(nextAutoAnswerMode("button")).toBe("always");
    expect(nextAutoAnswerMode(undefined)).toBe("always");
    expect(nextAutoAnswerMode("always")).toBe("off");
  });
});
