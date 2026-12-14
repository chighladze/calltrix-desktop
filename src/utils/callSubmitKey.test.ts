import { describe, expect, it } from "vitest";
import { shouldSubmitCallFromKey } from "./callSubmitKey";

describe("shouldSubmitCallFromKey", () => {
  it("accepts a primary Enter press", () => {
    expect(
      shouldSubmitCallFromKey({ key: "Enter", repeat: false, isComposing: false }),
    ).toBe(true);
  });

  it("ignores held Enter and IME composition", () => {
    expect(
      shouldSubmitCallFromKey({ key: "Enter", repeat: true, isComposing: false }),
    ).toBe(false);
    expect(
      shouldSubmitCallFromKey({ key: "Enter", repeat: false, isComposing: true }),
    ).toBe(false);
  });

  it("keeps Space available for normal button activation", () => {
    expect(
      shouldSubmitCallFromKey({ key: " ", repeat: false, isComposing: false }),
    ).toBe(false);
  });
});
