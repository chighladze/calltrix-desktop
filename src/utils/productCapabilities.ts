import type { DtmfMethod, SrtpMode, Transport } from "../types";

export const ALPHA_NETWORK_NOTICE =
  "Use a trusted test network only. Calls and messages are unencrypted.";

export const WINDOWS_ALPHA_CAPABILITIES = {
  releasePlatform: "windows",
  sipTransports: ["udp"] as const,
  srtp: false,
  ice: false,
  perAccountStun: false,
  outboundProxy: false,
  presence: false,
  videoCalls: false,
  conferenceCalls: false,
  blindTransfer: true,
  localCallRecording: false,
  unattendedAutoAnswer: false,
  dtmfMethods: ["auto", "sipInfo"] as const satisfies readonly DtmfMethod[],
} as const;

export interface SipAccountCapabilityValues {
  transport: Transport;
  srtp: SrtpMode;
  proxy: string;
  iceEnabled: boolean;
  stunServer: string;
  publishPresence: boolean;
}

export function getUnsupportedAccountCapabilityReasons(
  account: SipAccountCapabilityValues,
): string[] {
  const reasons: string[] = [];
  if (account.transport !== "udp") {
    reasons.push("Only UDP SIP transport is available");
  }
  if (account.srtp !== "disabled") {
    reasons.push("SRTP is not available");
  }
  if (account.proxy.trim()) {
    reasons.push("Outbound proxy routing is not available");
  }
  if (account.iceEnabled) {
    reasons.push("ICE is not available");
  }
  if (account.stunServer.trim()) {
    reasons.push("Per-account STUN is not available");
  }
  if (account.publishPresence) {
    reasons.push("SIP presence is not available");
  }
  return reasons;
}

export function isWindowsAlphaDtmfMethodSupported(method: DtmfMethod): boolean {
  return method === "auto" || method === "sipInfo";
}

export function applyWindowsAlphaAccountDefaults<T extends SipAccountCapabilityValues>(
  account: T,
): T {
  return {
    ...account,
    transport: "udp",
    srtp: "disabled",
    proxy: "",
    iceEnabled: false,
    stunServer: "",
    publishPresence: false,
  };
}
