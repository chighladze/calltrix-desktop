import type { RegistrationStatus } from "../types";
import { accountApi } from "./api";
import { getErrorText, HANDOVER_UNCONFIRMED, settingsRegistrationError } from "./sipRegistration";

export type RegistrationStatusAction = "go-online" | "go-offline";

interface MutableInFlightFlag {
  current: boolean;
}

interface ToggleRegistrationStatusOptions {
  accountId: string;
  status: RegistrationStatus;
  inFlight: MutableInFlightFlag;
  updateRegistrationStatus: (
    accountId: string,
    status: RegistrationStatus,
  ) => void;
  onPendingActionChange?: (
    action: RegistrationStatusAction | null,
  ) => void;
  shouldRemainOnline?: (accountId: string) => boolean;
  registerAccount?: (accountId: string) => Promise<void>;
  unregisterAccount?: (accountId: string) => Promise<void>;
}

export function getRegistrationStatusAction(
  status: RegistrationStatus,
): RegistrationStatusAction | null {
  if (status === "registering" || status === "unregistering") return null;
  return status === "registered" || status === "unregisterFailed" ? "go-offline" : "go-online";
}

export function registrationActionError(action: RegistrationStatusAction, error: unknown): string {
  if (action === "go-offline") return "Could not confirm going offline. Check the account status and retry.";
  if (getErrorText(error, "") === HANDOVER_UNCONFIRMED) return HANDOVER_UNCONFIRMED;
  return "Could not go online. Please try again.";
}

export async function toggleRegistrationStatus({
  accountId,
  status,
  inFlight,
  updateRegistrationStatus,
  onPendingActionChange,
  shouldRemainOnline = () => true,
  registerAccount = accountApi.register,
  unregisterAccount = accountApi.unregister,
}: ToggleRegistrationStatusOptions): Promise<RegistrationStatusAction | null> {
  const action = getRegistrationStatusAction(status);
  if (!action || inFlight.current) return null;

  inFlight.current = true;
  onPendingActionChange?.(action);

  try {
    if (action === "go-offline") {
      await unregisterAccount(accountId);
      updateRegistrationStatus(accountId, "unregistered");
      return action;
    }

    updateRegistrationStatus(accountId, "registering");
    try {
      await registerAccount(accountId);
    } catch (error) {
      const message = settingsRegistrationError(error);
      updateRegistrationStatus(accountId, { error: { message } });
      throw new Error(message);
    }

    if (!shouldRemainOnline(accountId)) {
      await unregisterAccount(accountId);
      updateRegistrationStatus(accountId, "unregistered");
    }

    return action;
  } finally {
    inFlight.current = false;
    onPendingActionChange?.(null);
  }
}
