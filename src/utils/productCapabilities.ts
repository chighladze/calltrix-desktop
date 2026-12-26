import type { DtmfMethod, SrtpMode, Transport } from "../types";

export const CONNECTION_PRESETS = [
  {
    id: "secure", label: "TLS + SRTP", detail: "recommended",
    transport: "tls", srtp: "required", port: "5061",
    notice: "Requires a trusted server certificate and SDES-SRTP. Calls fail if the server cannot encrypt audio. Protection extends to your provider.",
  },
  {
    id: "tls", label: "TLS only", detail: "plain audio",
    transport: "tls", srtp: "disabled", port: "5061",
    notice: "TLS protects signaling and messages to the server. Audio is unencrypted. Use a trusted test network only.",
  },
  {
    id: "udp", label: "UDP + RTP", detail: "compatibility",
    transport: "udp", srtp: "disabled", port: "5060",
    notice: "Use a trusted test network only. Calls and messages are unencrypted.",
  },
] as const;

export type SipConnectionPreset = typeof CONNECTION_PRESETS[number];

export function connectionPreset(account: Pick<SipAccountCapabilityValues, "transport" | "srtp">) {
  return CONNECTION_PRESETS.find(
    (preset) => preset.transport === account.transport && preset.srtp === account.srtp,
  );
}

export const WINDOWS_ALPHA_CAPABILITIES = {
  releasePlatform: "windows",
  sipTransports: ["tls", "udp"] as const,
  srtp: true,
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
  if (!connectionPreset(account)) {
    reasons.push("Choose a supported connection. SRTP requires TLS and cannot be optional.");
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
  const preset = connectionPreset(account) ?? CONNECTION_PRESETS[0];
  return {
    ...account,
    transport: preset.transport,
    srtp: preset.srtp,
    proxy: "",
    iceEnabled: false,
    stunServer: "",
    publishPresence: false,
  };
}
