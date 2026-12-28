import { describe, expect, it } from "vitest";
import {
  applyWindowsAlphaAccountDefaults,
  CONNECTION_PRESETS,
  getUnsupportedAccountCapabilityReasons,
  isWindowsAlphaDtmfMethodSupported,
  WINDOWS_ALPHA_CAPABILITIES,
} from "./productCapabilities";

describe("Windows alpha product capabilities", () => {
  it("exposes supported SIP transports and audio-only capabilities", () => {
    expect(WINDOWS_ALPHA_CAPABILITIES.releasePlatform).toBe("windows");
    expect(WINDOWS_ALPHA_CAPABILITIES.sipTransports).toEqual(["udp", "tcp", "udpTcp", "tls"]);
    expect([...new Set(CONNECTION_PRESETS.map(preset => preset.transport))]).toEqual(
      WINDOWS_ALPHA_CAPABILITIES.sipTransports,
    );
    expect(WINDOWS_ALPHA_CAPABILITIES.srtp).toBe(true);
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

    expect(getUnsupportedAccountCapabilityReasons(legacy)).toHaveLength(4);
    expect(applyWindowsAlphaAccountDefaults(legacy)).toMatchObject({
      transport: "tls", srtp: "required",
    });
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
      transport: "tls",
      srtp: "required",
      proxy: "",
      iceEnabled: false,
      stunServer: "",
      publishPresence: false,
    });
  });

  it("allows exactly the supported pairs and preserves them during remediation", () => {
    const base = { proxy: "", stunServer: "", iceEnabled: false, publishPresence: false };
    for (const { transport, srtp } of CONNECTION_PRESETS) {
      const account = { ...base, transport, srtp };
      expect(getUnsupportedAccountCapabilityReasons(account)).toEqual([]);
      expect(applyWindowsAlphaAccountDefaults({ ...account, iceEnabled: true })).toEqual(account);
    }
    for (const [transport, srtp] of [
      ["tls", "optional"], ["udp", "required"], ["udp", "optional"], ["tcp", "required"],
      ["tcp", "optional"], ["udpTcp", "required"], ["udpTcp", "optional"],
    ] as const) {
      expect(getUnsupportedAccountCapabilityReasons({ ...base, transport, srtp })).toHaveLength(1);
    }
  });

  it("allows only the DTMF methods implemented by the Windows alpha backend", () => {
    expect(isWindowsAlphaDtmfMethodSupported("auto")).toBe(true);
    expect(isWindowsAlphaDtmfMethodSupported("sipInfo")).toBe(true);
    expect(isWindowsAlphaDtmfMethodSupported("rfc2833")).toBe(false);
    expect(isWindowsAlphaDtmfMethodSupported("inband")).toBe(false);
  });
});
