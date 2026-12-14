export const DIALER_ACCOUNT_SETTINGS_STATE = {
  source: "dialer",
  openNewAccount: true,
} as const;

export interface AccountSettingsNavigationContext {
  source: "dialer" | "settings";
  returnTo: "/" | "/settings";
  openNewAccount: boolean;
}

export function resolveAccountSettingsNavigation(
  state: unknown,
): AccountSettingsNavigationContext {
  if (
    typeof state === "object" &&
    state !== null &&
    "source" in state &&
    state.source === "dialer"
  ) {
    return {
      source: "dialer",
      returnTo: "/",
      openNewAccount:
        "openNewAccount" in state && state.openNewAccount === true,
    };
  }

  return {
    source: "settings",
    returnTo: "/settings",
    openNewAccount: false,
  };
}
