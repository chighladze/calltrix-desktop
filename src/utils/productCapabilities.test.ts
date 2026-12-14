import { describe, expect, it } from "vitest";
import {
  applyWindowsAlphaAccountDefaults,
  getUnsupportedAccountCapabilityReasons,
  isWindowsAlphaDtmfMethodSupported,
  WINDOWS_ALPHA_CAPABILITIES,
} from "./productCapabilities";

describe("Windows alpha product capabilities", () => {
  it("exposes UDP audio-only capabilities", () => {
    expect(WINDOWS_ALPHA_CAPABILITIES.releasePlatform).toBe("windows");
    expect(WINDOWS_ALPHA_CAPABILITIES.sipTransports).toEqual(["udp"]);
    expect(WINDOWS_ALPHA_CAPABILITIES.srtp).toBe(false);
    expect(WINDOWS_ALPHA_CAPABILITIES.videoCalls).toBe(false);
    expect(WINDOWS_ALPHA_CAPABILITIES.conferenceCalls).toBe(false);
    expect(WINDOWS_ALPHA_CAPABILITIES.blindTransfer).toBe(true);
    expect(WINDOWS_ALPHA_CAPABILITIES.localCallRecording).toBe(false);
    expect(WINDOWS_ALPHA_CAPABILITIES.unattendedAutoAnswer).toBe(false);
  });

  it("reports legacy unsupported settings without mutating them", () => {
    const legacy = {
      transport: "tls" as const,
      srtp: "required" as const,
      proxy: "proxy.example",
      iceEnabled: true,
      stunServer: "stun.example",
      publishPresence: true,
    };

    expect(getUnsupportedAccountCapabilityReasons(legacy)).toHaveLength(6);
    expect(legacy).toEqual({
      transport: "tls",
      srtp: "required",
      proxy: "proxy.example",
      iceEnabled: true,
      stunServer: "stun.example",
      publishPresence: true,
    });
  });

  it("applies supported defaults only through an explicit remediation action", () => {
    const reset = applyWindowsAlphaAccountDefaults({
      label: "Legacy",
      transport: "tcp" as const,
      srtp: "optional" as const,
      proxy: "proxy.example",
      iceEnabled: true,
      stunServer: "stun.example",
      publishPresence: true,
    });

    expect(reset).toEqual({
      label: "Legacy",
      transport: "udp",
      srtp: "disabled",
      proxy: "",
      iceEnabled: false,
      stunServer: "",
      publishPresence: false,
    });
  });

  it("allows only the DTMF methods implemented by the Windows alpha backend", () => {
    expect(isWindowsAlphaDtmfMethodSupported("auto")).toBe(true);
    expect(isWindowsAlphaDtmfMethodSupported("sipInfo")).toBe(true);
    expect(isWindowsAlphaDtmfMethodSupported("rfc2833")).toBe(false);
    expect(isWindowsAlphaDtmfMethodSupported("inband")).toBe(false);
  });
});
