import type { DtmfMethod, SrtpMode, Transport } from "../types";

const PLAIN_NETWORK_NOTICE = "Use a trusted test network only. Calls and messages are unencrypted.";

export const DEFAULT_CONNECTION_PRESET = {
  id: "udp", label: "UDP + RTP", detail: "default",
  transport: "udp", srtp: "disabled", port: "5060",
  notice: PLAIN_NETWORK_NOTICE,
} as const;

export const SECURE_CONNECTION_PRESET = {
  id: "secure", label: "TLS + SRTP", detail: "recommended",
  transport: "tls", srtp: "required", port: "5061",
  notice: "Requires a trusted server certificate and SDES-SRTP. Calls fail if the server cannot encrypt audio. Protection extends to your provider.",
} as const;

export const CONNECTION_PRESETS = [
  DEFAULT_CONNECTION_PRESET,
  {
    id: "tcp", label: "TCP + RTP", detail: "unencrypted",
    transport: "tcp", srtp: "disabled", port: "5060",
    notice: PLAIN_NETWORK_NOTICE,
  },
  {
    id: "udpTcp", label: "UDP + TCP", detail: "by request size",
    transport: "udpTcp", srtp: "disabled", port: "5060",
    notice: `${PLAIN_NETWORK_NOTICE} Initial SIP requests use UDP unless they exceed 1,300 bytes or registration is already on TCP.`,
  },
  {
    id: "tls", label: "TLS only", detail: "plain audio",
    transport: "tls", srtp: "disabled", port: "5061",
    notice: "TLS protects signaling and messages to the server. Audio is unencrypted. Use a trusted test network only.",
  },
  SECURE_CONNECTION_PRESET,
] as const;

export type SipConnectionPreset = typeof CONNECTION_PRESETS[number];

export function connectionPreset(account: Pick<SipAccountCapabilityValues, "transport" | "srtp">) {
  return CONNECTION_PRESETS.find(
    (preset) => preset.transport === account.transport && preset.srtp === account.srtp,
  );
}

export const WINDOWS_ALPHA_CAPABILITIES = {
  releasePlatform: "windows",
  sipTransports: ["udp", "tcp", "udpTcp", "tls"] as const satisfies readonly Transport[],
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
  const preset = connectionPreset(account) ?? SECURE_CONNECTION_PRESET;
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
