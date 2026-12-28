import { describe, expect, it } from "vitest";
import { getFriendlyCallError } from "./callErrorPresentation";

it("explains incompatible security without echoing server details or suggesting fallback", () => {
  expect(getFriendlyCallError("TLS certificate error on private.invalid")).toBe(
    "TLS certificate verification failed. Check the registrar name and certificate trust.",
  );
  expect(getFriendlyCallError("TLS connection failed private.invalid")).toBe(
    "TLS connection failed. Check the server, TLS port and network.",
  );
  expect(getFriendlyCallError("TCP connection failed private.invalid")).toBe(
    "TCP connection failed. Check the server, TCP port and network.",
  );
  expect(getFriendlyCallError("Mixed SIP TCP connection failed")).toBe(
    "This request needs TCP. Check whether your provider accepts TCP on this port.",
  );
  expect(getFriendlyCallError("TCP connection closed private.invalid")).toBe(
    "TCP connection closed. Reconnect to continue.",
  );
  expect(getFriendlyCallError("SRTP unavailable private.invalid")).toBe(
    "Secure audio could not be negotiated. Check that your PBX supports mandatory SDES-SRTP and G.711.",
  );
});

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
