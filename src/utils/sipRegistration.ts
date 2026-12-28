import type { RegistrationStatus } from "../types";
import { accountApi } from "./api";

export const AUTO_REGISTER_TIMEOUT_MS = 33000;
export const AUTO_REGISTER_POLL_MS = 400;
export const MIXED_TCP_ERROR = "Mixed SIP TCP connection failed";
export const MIXED_TCP_GUIDANCE = "This request needs TCP. Check whether your provider accepts TCP on this port.";
export const HANDOVER_UNCONFIRMED = "Previous SIP account disconnection was not confirmed. Check its status and try again.";

export type RegistrationStatusKind = "unregistered" | "registering" | "registered" | "unregistering" | "unregisterFailed" | "error";

type RegistrationStatusReader = (accountId: string) => RegistrationStatus;
type RegistrationStatusWriter = (accountId: string, status: RegistrationStatus) => void;

interface EnsureSipRegistrationOptions {
  accountId: string;
  getStoredRegistrationStatus: RegistrationStatusReader;
  updateRegistrationStatus: RegistrationStatusWriter;
  registerAccount?: (accountId: string) => Promise<void>;
  getBackendRegistrationStatus?: (accountId: string) => Promise<RegistrationStatus>;
  timeoutMs?: number;
  pollMs?: number;
  delayMs?: (ms: number) => Promise<void>;
  now?: () => number;
}

export function getRegistrationStatusKind(status: RegistrationStatus): RegistrationStatusKind {
  return typeof status === "string" ? status : "error";
}

export function getRegistrationErrorMessage(status: RegistrationStatus): string | null {
  if (typeof status === "string") {
    return null;
  }

  return status.error.message || "SIP registration failed.";
}

export function getErrorText(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim()) {
    return error.message;
  }
  if (typeof error === "string" && error.trim()) {
    return error;
  }

  return fallback;
}

/** Only renderer-owned copy and the three-digit SIP response can reach the UI. */
export function unregisterFailureMessage(message?: string): string | undefined {
  switch (message) {
    case "Unregister was not confirmed before timeout":
      return "Timed out waiting for the SIP server to confirm disconnection.";
    case "Registrar did not confirm removal of this binding":
      return "The SIP server still lists this account's contact.";
    case "Auth challenge missing":
    case "Failed to compute digest":
      return "Calltrix could not complete SIP authentication for disconnection.";
    case "Authentication retry limit reached":
      return "The SIP server requested authentication again after the retry limit.";
    case "Registrar address is unavailable":
      return "The SIP server address is unavailable.";
    case "SIP socket not available":
    case "Could not send SIP REGISTER datagram":
      return "Calltrix could not send the disconnection request.";
    case "Unregister was rejected":
      return "The SIP server rejected the disconnection request.";
    case "423 Interval Too Brief":
      return "The SIP server rejected disconnection (SIP 423).";
    default:
      if (message?.length === 7 && /^SIP [3-6]\d{2}$/.test(message)) {
        return `The SIP server rejected disconnection (SIP ${message.slice(4)}).`;
      }
      return undefined;
  }
}

export function settingsRegistrationError(error: unknown): string {
  const label = friendlyRegistrationMessage(getErrorText(error, ""));
  return label && label !== "Reg. failed" ? label : "Could not connect this SIP account. Please try again.";
}

export function isStreamRegistrationError(status: RegistrationStatus | undefined): boolean {
  return typeof status === "object" && /\b(?:TLS|TCP)\b/i.test(status.error.message);
}

export function friendlyRegistrationMessage(raw: string | null): string | null {
  if (!raw) return null;
  if (raw === HANDOVER_UNCONFIRMED) return HANDOVER_UNCONFIRMED;
  const message = raw.toLowerCase();
  if (/\btls\b/.test(message)) {
    if (message.includes("certificate")) {
      return "TLS certificate verification failed. Check the registrar name and certificate trust.";
    }
    if (message.includes("closed")) return "TLS connection closed. Reconnect to continue.";
    return "TLS connection failed. Check the server, TLS port and network.";
  }
  if (/\btcp\b/.test(message)) {
    if (message.includes("closed")) return "TCP connection closed. Reconnect to continue.";
    return "TCP connection failed. Check the server, TCP port and network.";
  }
  if (message === "auth failed" || /403|forbidden|401|unauthorized/.test(message)) return "Auth failed";
  if (/404|not found/.test(message)) return "Server not found";
  if (/408|timeout|timed out/.test(message)) return "Timeout";
  if (/dns|resolve|host/.test(message)) return "DNS error";
  if (/network|unreachable|refused|connection/.test(message)) return "No connection";
  return "Reg. failed";
}

function delay(ms: number) {
  return new Promise<void>((resolve) => setTimeout(resolve, ms));
}

function assertTerminalRegistrationStatus(status: RegistrationStatus) {
  if (status === "registered") {
    return true;
  }

  const errorMessage = getRegistrationErrorMessage(status);
  if (errorMessage) {
    throw new Error(errorMessage);
  }

  return false;
}

export async function ensureSipAccountRegistered({
  accountId,
  getStoredRegistrationStatus,
  updateRegistrationStatus,
  registerAccount = accountApi.register,
  getBackendRegistrationStatus = accountApi.getRegistrationStatus,
  timeoutMs = AUTO_REGISTER_TIMEOUT_MS,
  pollMs = AUTO_REGISTER_POLL_MS,
  delayMs = delay,
  now = Date.now,
}: EnsureSipRegistrationOptions) {
  const currentStatus = getStoredRegistrationStatus(accountId);
  if (currentStatus === "registered") {
    return;
  }

  updateRegistrationStatus(accountId, "registering");

  try {
    await registerAccount(accountId);
  } catch (error) {
    const message = getErrorText(error, "Failed to register SIP account.");
    updateRegistrationStatus(accountId, { error: { message } });
    throw new Error(message);
  }

  const deadline = now() + timeoutMs;
  while (now() < deadline) {
    if (assertTerminalRegistrationStatus(getStoredRegistrationStatus(accountId))) {
      return;
    }

    const backendStatus = await getBackendRegistrationStatus(accountId);

    if (assertTerminalRegistrationStatus(getStoredRegistrationStatus(accountId))) {
      return;
    }

    updateRegistrationStatus(accountId, backendStatus);

    if (assertTerminalRegistrationStatus(backendStatus)) {
      return;
    }

    await delayMs(pollMs);
  }

  const timeoutMessage = "SIP registration timed out before the call could start.";
  updateRegistrationStatus(accountId, { error: { message: timeoutMessage } });
  throw new Error(timeoutMessage);
}
