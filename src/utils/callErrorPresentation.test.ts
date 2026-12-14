import { describe, expect, it } from "vitest";
import { getFriendlyCallError } from "./callErrorPresentation";

describe("call error presentation", () => {
  it("explains the dial length boundary", () => {
    expect(getFriendlyCallError("Dial target is too long")).toContain(
      "maximum 64 characters",
    );
  });

  it("explains leading-only plus placement", () => {
    expect(getFriendlyCallError("Dial target contains unsupported characters")).toContain(
      "+ is allowed only at the beginning",
    );
  });

  it("asks for an explicit reconnect after account settings change", () => {
    expect(
      getFriendlyCallError(
        "SIP account is not registered with the current configuration",
      ),
    ).toBe(
      "Cannot make call: reconnect this SIP account to apply its updated settings.",
    );
  });
});
