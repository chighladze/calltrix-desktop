import { getErrorText, MIXED_TCP_ERROR, MIXED_TCP_GUIDANCE, settingsRegistrationError } from "./sipRegistration";

export const SECURE_AUDIO_NEGOTIATION_FAILED =
  "Secure audio could not be negotiated. Check that your PBX supports mandatory SDES-SRTP and G.711.";

export function getFriendlyCallError(error: unknown): string {
  const message = getErrorText(error, "").toLowerCase();
  if (message === MIXED_TCP_ERROR.toLowerCase()) return MIXED_TCP_GUIDANCE;

  if (message.includes("srtp")) {
    return SECURE_AUDIO_NEGOTIATION_FAILED;
  }
  if (/\b(?:tls|tcp)\b/.test(message)) return settingsRegistrationError(message);

  if (message.includes("dial target is too long")) {
    return "Cannot make call: the number is too long (maximum 64 characters).";
  }
  if (
    message.includes("dial target") ||
    message.includes("unsupported characters")
  ) {
    return "Cannot make call: use digits, * or #; + is allowed only at the beginning of an international number.";
  }
  if (message.includes("timeout")) {
    return "Cannot make call: registration timed out. Check network and SIP server.";
  }
  if (message.includes("cannot resolve")) {
    return "Cannot make call: SIP server cannot be resolved.";
  }
  if (
    message.includes("current configuration") ||
    message.includes("reconnect")
  ) {
    return "Cannot make call: reconnect this SIP account to apply its updated settings.";
  }
  if (message.includes("socket")) {
    return "Cannot make call: SIP socket is not available.";
  }
  if (message.includes("forbidden") || message.includes("403")) {
    return "Cannot make call: account authentication failed. Check login/password.";
  }
  if (message.includes("unauthorized") || message.includes("401")) {
    return "Cannot make call: unauthorized account credentials.";
  }
  if (message.includes("offline") || message.includes("registration")) {
    return "Cannot make call: SIP is offline or registration failed.";
  }
  if (message.includes("another call") || message.includes("incoming call")) {
    return "Cannot make call: finish the current call first.";
  }

  return "Cannot make call right now. Please check SIP account status.";
}
