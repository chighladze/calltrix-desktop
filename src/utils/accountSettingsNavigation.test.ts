import { describe, expect, it } from "vitest";
import {
  DIALER_ACCOUNT_SETTINGS_STATE,
  resolveAccountSettingsNavigation,
} from "./accountSettingsNavigation";

describe("account settings navigation", () => {
  it("opens account creation and returns to the dialer for dialer navigation", () => {
    expect(
      resolveAccountSettingsNavigation(DIALER_ACCOUNT_SETTINGS_STATE),
    ).toEqual({
      source: "dialer",
      returnTo: "/",
      openNewAccount: true,
    });
  });

  it("defaults direct and invalid navigation to the settings hub", () => {
    expect(resolveAccountSettingsNavigation(null)).toEqual({
      source: "settings",
      returnTo: "/settings",
      openNewAccount: false,
    });
    expect(
      resolveAccountSettingsNavigation({
        source: "external",
        returnTo: "https://example.invalid",
      }),
    ).toEqual({
      source: "settings",
      returnTo: "/settings",
      openNewAccount: false,
    });
  });
});
