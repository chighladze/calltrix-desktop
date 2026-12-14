import { describe, expect, it, vi } from "vitest";
import type { RegistrationStatus } from "../types";
import { ensureSipAccountRegistered } from "./sipRegistration";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

describe("ensureSipAccountRegistered", () => {
  it("does not register again when the account is already online", async () => {
    const registerAccount = vi.fn(async () => {});
    const getBackendRegistrationStatus = vi.fn(async () => "registered" as RegistrationStatus);
    const updateRegistrationStatus = vi.fn();

    await ensureSipAccountRegistered({
      accountId: "acc-1",
      getStoredRegistrationStatus: () => "registered",
      updateRegistrationStatus,
      registerAccount,
      getBackendRegistrationStatus,
    });

    expect(registerAccount).not.toHaveBeenCalled();
    expect(getBackendRegistrationStatus).not.toHaveBeenCalled();
    expect(updateRegistrationStatus).not.toHaveBeenCalled();
  });

  it("registers an offline account and waits until the backend reports online", async () => {
    let storedStatus: RegistrationStatus = "unregistered";
    const backendStatuses: RegistrationStatus[] = ["registering", "registered"];
    const registerAccount = vi.fn(async () => {});
    const getBackendRegistrationStatus = vi.fn(async () => backendStatuses.shift() ?? "registered");
    const updateRegistrationStatus = vi.fn((_: string, status: RegistrationStatus) => {
      storedStatus = status;
    });

    await ensureSipAccountRegistered({
      accountId: "acc-1",
      getStoredRegistrationStatus: () => storedStatus,
      updateRegistrationStatus,
      registerAccount,
      getBackendRegistrationStatus,
      delayMs: vi.fn(async () => {}),
    });

    expect(registerAccount).toHaveBeenCalledWith("acc-1");
    expect(getBackendRegistrationStatus).toHaveBeenCalledTimes(2);
    expect(updateRegistrationStatus.mock.calls.map((call) => call[1])).toEqual([
      "registering",
      "registering",
      "registered",
    ]);
  });

  it("preserves an event error when backend status has already fallen back to unregistered", async () => {
    let storedStatus: RegistrationStatus = "unregistered";
    const registerAccount = vi.fn(async () => {});
    const updateRegistrationStatus = vi.fn((_: string, status: RegistrationStatus) => {
      storedStatus = status;
    });
    const getBackendRegistrationStatus = vi.fn(async () => {
      storedStatus = { error: { message: "403 Forbidden" } };
      return "unregistered" as RegistrationStatus;
    });

    await expect(
      ensureSipAccountRegistered({
        accountId: "acc-1",
        getStoredRegistrationStatus: () => storedStatus,
        updateRegistrationStatus,
        registerAccount,
        getBackendRegistrationStatus,
        delayMs: vi.fn(async () => {}),
      }),
    ).rejects.toThrow("403 Forbidden");

    expect(updateRegistrationStatus).toHaveBeenCalledWith("acc-1", "registering");
    expect(updateRegistrationStatus).not.toHaveBeenCalledWith("acc-1", "unregistered");
  });

  it("stores a registration command failure as an error status", async () => {
    let storedStatus: RegistrationStatus = "unregistered";
    const updateRegistrationStatus = vi.fn((_: string, status: RegistrationStatus) => {
      storedStatus = status;
    });

    await expect(
      ensureSipAccountRegistered({
        accountId: "acc-1",
        getStoredRegistrationStatus: () => storedStatus,
        updateRegistrationStatus,
        registerAccount: vi.fn(async () => {
          throw new Error("Cannot resolve SIP server");
        }),
        getBackendRegistrationStatus: vi.fn(async () => "unregistered" as RegistrationStatus),
      }),
    ).rejects.toThrow("Cannot resolve SIP server");

    expect(updateRegistrationStatus).toHaveBeenNthCalledWith(1, "acc-1", "registering");
    expect(updateRegistrationStatus).toHaveBeenNthCalledWith(2, "acc-1", {
      error: { message: "Cannot resolve SIP server" },
    });
  });
});
