import { describe, expect, it, vi } from "vitest";
import type { RegistrationStatus } from "../types";
import {
  getRegistrationStatusAction,
  registrationActionError,
  toggleRegistrationStatus,
} from "./registrationStatusToggle";
import { HANDOVER_UNCONFIRMED } from "./sipRegistration";

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

describe("registration status toggle", () => {
  it("maps only terminal states to an action", () => {
    expect(getRegistrationStatusAction("registered")).toBe("go-offline");
    expect(getRegistrationStatusAction("unregistered")).toBe("go-online");
    expect(
      getRegistrationStatusAction({ error: { message: "Timeout" } }),
    ).toBe("go-online");
    expect(getRegistrationStatusAction("registering")).toBeNull();
    expect(getRegistrationStatusAction("unregistering")).toBeNull();
    expect(getRegistrationStatusAction("unregisterFailed")).toBe("go-offline");
  });

  it("registers an offline account and exposes the pending lifecycle", async () => {
    const updateRegistrationStatus = vi.fn();
    const onPendingActionChange = vi.fn();
    const registerAccount = vi.fn(async () => {});
    const unregisterAccount = vi.fn(async () => {});
    const inFlight = { current: false };

    await expect(
      toggleRegistrationStatus({
        accountId: "account-1",
        status: "unregistered",
        inFlight,
        updateRegistrationStatus,
        onPendingActionChange,
        registerAccount,
        unregisterAccount,
      }),
    ).resolves.toBe("go-online");

    expect(registerAccount).toHaveBeenCalledOnce();
    expect(registerAccount).toHaveBeenCalledWith("account-1");
    expect(unregisterAccount).not.toHaveBeenCalled();
    expect(updateRegistrationStatus).toHaveBeenCalledWith(
      "account-1",
      "registering",
    );
    expect(onPendingActionChange).toHaveBeenNthCalledWith(1, "go-online");
    expect(onPendingActionChange).toHaveBeenLastCalledWith(null);
    expect(inFlight.current).toBe(false);
  });

  it("unregisters an online account before exposing Offline", async () => {
    const updateRegistrationStatus = vi.fn();
    const unregisterAccount = vi.fn(async () => {});

    await toggleRegistrationStatus({
      accountId: "account-1",
      status: "registered",
      inFlight: { current: false },
      updateRegistrationStatus,
      unregisterAccount,
    });

    expect(unregisterAccount).toHaveBeenCalledOnce();
    expect(updateRegistrationStatus).toHaveBeenCalledOnce();
    expect(updateRegistrationStatus).toHaveBeenCalledWith(
      "account-1",
      "unregistered",
    );
  });

  it("keeps a register rejection retryable instead of leaving Connecting", async () => {
    const updates: RegistrationStatus[] = [];

    await expect(
      toggleRegistrationStatus({
        accountId: "account-1",
        status: "unregistered",
        inFlight: { current: false },
        updateRegistrationStatus: (_accountId, status) => updates.push(status),
        registerAccount: vi.fn(async () => {
          throw new Error("Network unavailable for private-endpoint");
        }),
      }),
    ).rejects.toThrow("No connection");

    expect(updates).toEqual([
      "registering",
      { error: { message: "No connection" } },
    ]);
  });

  it("keeps an actionable handover failure and describes a failed Offline retry", () => {
    expect(registrationActionError("go-online", new Error(HANDOVER_UNCONFIRMED))).toBe(HANDOVER_UNCONFIRMED);
    expect(registrationActionError("go-online", "private backend text")).toBe("Could not go online. Please try again.");
    const retryAction = getRegistrationStatusAction("unregisterFailed");
    expect(registrationActionError(retryAction!, "private backend text")).toBe("Could not confirm going offline. Check the account status and retry.");
  });

  it("does not show a false Offline state when unregister rejects", async () => {
    const updateRegistrationStatus = vi.fn();

    await expect(
      toggleRegistrationStatus({
        accountId: "account-1",
        status: "registered",
        inFlight: { current: false },
        updateRegistrationStatus,
        unregisterAccount: vi.fn(async () => {
          throw new Error("IPC unavailable");
        }),
      }),
    ).rejects.toThrow("IPC unavailable");

    expect(updateRegistrationStatus).not.toHaveBeenCalled();
  });

  it("suppresses repeated activation while a command is in flight", async () => {
    const pendingRegister = deferred();
    const registerAccount = vi.fn(() => pendingRegister.promise);
    const updateRegistrationStatus = vi.fn();
    const inFlight = { current: false };
    const options = {
      accountId: "account-1",
      status: "unregistered" as const,
      inFlight,
      updateRegistrationStatus,
      registerAccount,
    };

    const first = toggleRegistrationStatus(options);
    const repeated = toggleRegistrationStatus(options);

    await expect(repeated).resolves.toBeNull();
    expect(registerAccount).toHaveBeenCalledOnce();

    pendingRegister.resolve();
    await expect(first).resolves.toBe("go-online");
  });

  it("cleans up a late registration after the selected account changes", async () => {
    const updateRegistrationStatus = vi.fn();
    const pendingRegister = deferred();
    const registerAccount = vi.fn(() => pendingRegister.promise);
    const unregisterAccount = vi.fn(async () => {});
    let selectedAccountId = "account-a";

    const registration = toggleRegistrationStatus({
      accountId: "account-a",
      status: "unregistered",
      inFlight: { current: false },
      updateRegistrationStatus,
      shouldRemainOnline: (accountId) => selectedAccountId === accountId,
      registerAccount,
      unregisterAccount,
    });

    selectedAccountId = "account-b";
    pendingRegister.resolve();
    await registration;

    expect(registerAccount).toHaveBeenCalledWith("account-a");
    expect(unregisterAccount).toHaveBeenCalledWith("account-a");
    expect(updateRegistrationStatus).toHaveBeenLastCalledWith(
      "account-a",
      "unregistered",
    );
  });

  it("does nothing while registration is already pending", async () => {
    const registerAccount = vi.fn(async () => {});
    const unregisterAccount = vi.fn(async () => {});
    const updateRegistrationStatus = vi.fn();

    await expect(
      toggleRegistrationStatus({
        accountId: "account-1",
        status: "registering",
        inFlight: { current: false },
        updateRegistrationStatus,
        registerAccount,
        unregisterAccount,
      }),
    ).resolves.toBeNull();

    expect(registerAccount).not.toHaveBeenCalled();
    expect(unregisterAccount).not.toHaveBeenCalled();
    expect(updateRegistrationStatus).not.toHaveBeenCalled();
  });
});
