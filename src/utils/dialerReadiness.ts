import type { Account, RegistrationStatus } from "../types";
import { getUnsupportedAccountCapabilityReasons } from "./productCapabilities";

export function getDialerReadiness(account: Account | undefined, status: RegistrationStatus, switchingAccounts = false) {
  if (switchingAccounts) return { ready: false, message: "Finishing account switch… Wait before going Online." };
  if (!account) return { ready: false, message: "Add or select a SIP account to make calls." };
  if (!account.enabled) return { ready: false, message: "This account is disabled. Enable it in Settings." };
  if (getUnsupportedAccountCapabilityReasons(account).length > 0) {
    return { ready: false, message: "This account uses unsupported options. Review it in Settings." };
  }
  if (status === "registered") return { ready: true, message: "Online · Ready to call" };
  if (status === "registering") return { ready: false, message: "Connecting account… Wait for Online before calling." };
  if (status === "unregistering") return { ready: false, message: "Disconnecting account…" };
  if (status === "unregisterFailed") return { ready: false, message: "Offline status unconfirmed. Retry from the status control above." };
  if (typeof status === "object") return { ready: false, message: "Registration failed. Review Settings, then go online above." };
  return { ready: false, message: "Account offline. Use the status control above to go online." };
}
