import { describe, expect, it } from "vitest";
import { isPrimaryTitleBarDoubleClick } from "./titleBarDoubleClick";

describe("isPrimaryTitleBarDoubleClick", () => {
  it("accepts the primary mouse button", () => {
    expect(isPrimaryTitleBarDoubleClick({ button: 0 })).toBe(true);
  });

  it("rejects middle and secondary mouse buttons", () => {
    expect(isPrimaryTitleBarDoubleClick({ button: 1 })).toBe(false);
    expect(isPrimaryTitleBarDoubleClick({ button: 2 })).toBe(false);
  });
});
