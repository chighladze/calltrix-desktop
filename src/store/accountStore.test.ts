import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AppSettings } from "../types";
import { accountApi, settingsApi } from "../utils/api";
import { getDialerReadiness } from "../utils/dialerReadiness";
import { getRegistrationStatusAction, toggleRegistrationStatus } from "../utils/registrationStatusToggle";
import { useAccountStore } from "./accountStore";

vi.mock("../utils/api", () => ({
  accountApi: { unregister: vi.fn() },
  settingsApi: { patch: vi.fn() },
}));

function deferred() {
  let resolve!: () => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<void>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

beforeEach(() => {
  vi.resetAllMocks();
  useAccountStore.setState(useAccountStore.getInitialState(), true);
  vi.mocked(settingsApi.patch).mockResolvedValue({ selectedAccountId: "account-b" } as AppSettings);
});

describe("SIP disconnection evidence", () => {
  it("allows a retry after a rejected disconnect whose terminal event never arrived", async () => {
    const store = useAccountStore.getState();
    store.updateRegistrationStatus("a", "registered");
    await expect(store.runRegistrationCommand("a", "go-offline", async () => {
      store.applyRegistrationEvent("a", "unregistering", "");
      throw new Error("private IPC detail");
    })).rejects.toThrow();
    expect(store.getStatus("a")).toBe("unregisterFailed");
    expect(getRegistrationStatusAction(store.getStatus("a"))).toBe("go-offline");
    expect(useAccountStore.getState().pendingRegistrationActions.size).toBe(0);
    expect(useAccountStore.getState().unregisterFailureMessages.get("a")).toContain("Could not confirm");
  });

  it("keeps the safe SIP reason and does not retry automatically for a queued switch", async () => {
    const store = useAccountStore.getState();
    useAccountStore.setState({ selectedAccountId: "a", registrationStatuses: { a: "registered" } });
    const pending = deferred();
    const changing = store.runRegistrationCommand("a", "go-offline", () => pending.promise);
    store.setSelectedAccountId("b");
    store.applyRegistrationEvent("a", "unregisterFailed", "SIP 503");
    pending.reject(new Error("private IPC detail"));
    await expect(changing).rejects.toThrow();
    expect(useAccountStore.getState()).toMatchObject({ selectedAccountId: "a", queuedSelectionId: null });
    expect(store.getStatus("a")).toBe("unregisterFailed");
    expect(useAccountStore.getState().unregisterFailureMessages.get("a")).toContain("SIP 503");
    expect(accountApi.unregister).not.toHaveBeenCalled();
    expect(settingsApi.patch).not.toHaveBeenCalled();
  });

  it.each(["unregistered", "error"])("keeps a newer %s event on a late switch rejection", async status => {
    const store = useAccountStore.getState();
    const message = "TLS connection closed. Reconnect to continue.";
    const pending = deferred();
    vi.mocked(accountApi.unregister).mockReturnValue(pending.promise);
    const log = vi.spyOn(console, "error").mockImplementation(() => undefined);
    try {
      useAccountStore.setState({ selectedAccountId: "a", registrationStatuses: { a: "registered" } });
      store.setSelectedAccountId("b");
      store.applyRegistrationEvent("a", status, message);
      pending.reject(new Error("late IPC failure"));
      await vi.waitFor(() => expect(useAccountStore.getState().switchingAccountIds).toEqual([]));
      expect(store.getStatus("a")).toEqual(status === "error" ? { error: { message } } : "unregistered");
      expect(useAccountStore.getState().selectedAccountId).toBe(status === "error" ? "a" : "b");
      expect(useAccountStore.getState().unregisterFailureMessages.has("a")).toBe(false);
    } finally {
      log.mockRestore();
    }
  });

  it.each(["event first", "command first"])("preserves the cause for the correct account with %s", async (order) => {
    const store = useAccountStore.getState();
    const pending = deferred();
    vi.mocked(accountApi.unregister).mockReturnValue(pending.promise);
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => undefined);
    try {
      useAccountStore.setState({ selectedAccountId: "a", registrationStatuses: { a: "registered" } });
      store.setSelectedAccountId("b");
      const reportFailure = () => store.applyRegistrationEvent("a", "unregisterFailed", "SIP 503");
      if (order === "event first") reportFailure();
      pending.reject(new Error("private backend text"));
      await vi.waitFor(() => expect(useAccountStore.getState().switchingAccountIds).toEqual([]));
      if (order === "command first") reportFailure();
      store.applyRegistrationSnapshot("a", "registered", "unregistering");
      store.applyRegistrationSnapshot("a", "unregisterFailed", "unregisterFailed");
      expect(store.getStatus("a")).toBe("unregisterFailed");
      expect(useAccountStore.getState().unregisterFailureMessages.get("a")).toContain("SIP 503");
      expect(useAccountStore.getState().unregisterFailureMessages.has("b")).toBe(false);
      expect(JSON.stringify(consoleError.mock.calls)).not.toContain("private backend text");
    } finally {
      consoleError.mockRestore();
    }
  });

  it("clears the previous reason on retry, on recovery and when an account is removed", async () => {
    const store = useAccountStore.getState();
    const detail = () => useAccountStore.getState().unregisterFailureMessages.get("a");
    store.applyRegistrationEvent("a", "unregisterFailed", "Unregister was not confirmed before timeout");
    expect(detail()).toContain("Timed out");
    await store.runRegistrationCommand("a", "go-offline", async () => {
      expect(detail()).toBeUndefined();
      store.applyRegistrationEvent("a", "unregisterFailed", "SIP 403");
    });
    expect(detail()).toContain("SIP 403");
    store.applyRegistrationEvent("a", "unregistered", "");
    expect(store.getStatus("a")).toBe("unregistered");
    expect(getRegistrationStatusAction(store.getStatus("a"))).toBe("go-online");
    expect(detail()).toBeUndefined();
    store.applyRegistrationEvent("a", "unregisterFailed", "SIP 503");
    store.setAccounts([]);
    expect(detail()).toBeUndefined();
    store.applyRegistrationEvent("a", "error", "SIP 486");
    expect(store.getStatus("a")).toEqual({ error: { message: "SIP 486" } });
  });

  it("displays only known failure messages or a complete numeric SIP response", () => {
    const store = useAccountStore.getState();
    const detail = () => useAccountStore.getState().unregisterFailureMessages.get("a");
    for (const raw of [
      "SIP 403 private detail", "private SIP 503", "SIP 200", "SIP 700", "Auth challenge missing: secret",
      "Registrar did not confirm removal of this binding",
    ]) {
      store.applyRegistrationEvent("a", "unregistering", "");
      store.applyRegistrationEvent("a", "unregisterFailed", raw);
      expect(store.getStatus("a")).toBe("unregisterFailed");
      expect(detail()).toBeUndefined();
    }
    store.applyRegistrationEvent("a", "unregisterFailed", "Unregister was rejected");
    expect(detail()).toContain("rejected");
    store.applyRegistrationEvent("a", "unregisterFailed", "private detail from another attempt");
    expect(detail()).toBeUndefined();
    store.applyRegistrationEvent("a", "unregistering", "");
    store.applyRegistrationEvent("a", "unregisterFailed", "Authentication retry limit reached");
    expect(detail()).toContain("authentication");
    store.applyRegistrationEvent("a", "unregistering", "");
    store.applyRegistrationEvent("a", "unregisterFailed", "Could not send SIP REGISTER datagram");
    expect(detail()).toContain("send");
  });
});

describe("selected account transition", () => {
  it("cancels a queued switch when the original account is selected again", async () => {
    const store = useAccountStore.getState();
    useAccountStore.setState({ selectedAccountId: "a" });
    const pending = deferred();
    const changing = store.runRegistrationCommand("a", "go-online", () => pending.promise);
    store.setSelectedAccountId("b");
    store.setSelectedAccountId("a");
    store.applyRegistrationEvent("a", "registered", "");
    pending.resolve();
    await changing;
    expect(useAccountStore.getState().selectedAccountId).toBe("a");
    expect(accountApi.unregister).not.toHaveBeenCalled();
    expect(settingsApi.patch).not.toHaveBeenCalled();
  });

  it.each(["registered", "unregistered"] as const)("honors a switch made while %s without a second disconnect", async status => {
    const store = useAccountStore.getState();
    useAccountStore.setState({ selectedAccountId: "a", registrationStatuses: { a: status } });
    const pending = deferred();
    const register = vi.fn(() => pending.promise);
    vi.mocked(accountApi.unregister).mockResolvedValue(undefined);
    if (status === "registered") vi.mocked(accountApi.unregister).mockReturnValueOnce(pending.promise);
    const changing = store.runRegistrationCommand("a", getRegistrationStatusAction(status)!, () =>
      toggleRegistrationStatus({
        accountId: "a",
        status,
        inFlight: { current: false },
        registerAccount: register,
        updateRegistrationStatus: store.updateRegistrationStatus,
        shouldRemainOnline: id => useAccountStore.getState().selectedAccountId === id,
      }));
    store.setSelectedAccountId("b");
    expect(settingsApi.patch).not.toHaveBeenCalled();
    expect(accountApi.unregister).toHaveBeenCalledTimes(status === "registered" ? 1 : 0);
    pending.resolve();
    await changing;
    await vi.waitFor(() => expect(useAccountStore.getState().switchingAccountIds).toEqual([]));
    expect(useAccountStore.getState().selectedAccountId).toBe("b");
    expect(store.getStatus("a")).toBe("unregistered");
    expect(accountApi.unregister).toHaveBeenCalledOnce();
    expect(settingsApi.patch).toHaveBeenCalledExactlyOnceWith({ selectedAccountId: "b" });
  });

  it.each([
    "TLS certificate verification failed. Check the SIP server name and certificate trust.",
    "TLS connection failed. Check the SIP server, TLS port and network.",
    "TLS connection closed. Reconnect to continue.",
    "TCP connection failed. Check the SIP server, port and network.",
    "TCP connection closed. Reconnect to continue.",
  ])("keeps TCP and TLS failures through offline startup polls until retry: %s", async message => {
    const store = useAccountStore.getState();
    store.applyRegistrationEvent("a", "error", message);
    const failure = store.getStatus("a");
    store.applyRegistrationSnapshot("a", "unregistered", failure);
    expect(store.getStatus("a")).toEqual({ error: { message } });
    await store.runRegistrationCommand("a", "go-online", async () => {
      store.updateRegistrationStatus("a", "registering");
      store.applyRegistrationSnapshot("a", "unregistered", failure);
      expect(store.getStatus("a")).toBe("registering");
      store.applyRegistrationEvent("a", "registered", "");
    });
    expect(store.getStatus("a")).toBe("registered");
  });

  it("accepts native success and errors during a pending command and rejects superseded reads", async () => {
    const pending = deferred();
    const store = useAccountStore.getState();
    const id = "account-b";
    const changing = store.runRegistrationCommand(id, "go-online", () => {
      store.updateRegistrationStatus(id, "registering");
      return pending.promise;
    });
    const duplicate = vi.fn();
    await store.runRegistrationCommand(id, "go-online", duplicate);
    expect(duplicate).not.toHaveBeenCalled();
    store.applyRegistrationSnapshot(id, "registered", "registering");
    expect(store.getStatus(id)).toBe("registered");
    store.applyRegistrationSnapshot(id, "unregistered", "registering");
    expect(store.getStatus(id)).toBe("registered");
    store.updateRegistrationStatus(id, { error: { message: "Auth failed" } });
    store.applyRegistrationSnapshot(id, "registered", "registered");
    expect(store.getStatus(id)).toEqual({ error: { message: "Auth failed" } });
    pending.resolve();
    await changing;
    expect(useAccountStore.getState().pendingRegistrationActions.size).toBe(0);
  });
  it("keeps the previous account disconnecting and blocks new Online until confirmation", async () => {
    const pending = deferred();
    vi.mocked(accountApi.unregister).mockReturnValue(pending.promise);
    useAccountStore.setState({
      selectedAccountId: "account-a",
      registrationStatuses: { "account-a": "registered", "account-b": "unregistered" },
    });

    useAccountStore.getState().setSelectedAccountId("account-b");
    expect(useAccountStore.getState()).toMatchObject({
      selectedAccountId: "account-b",
      switchingAccountIds: ["account-a"],
      registrationStatuses: { "account-a": "unregistering", "account-b": "unregistered" },
    });
    expect(getDialerReadiness(undefined, "unregistered", useAccountStore.getState().switchingAccountIds.length > 0)).toMatchObject({
      ready: false, message: expect.stringContaining("Finishing account switch"),
    });
    expect(accountApi.unregister).toHaveBeenCalledOnce();
    expect(accountApi.unregister).toHaveBeenCalledWith("account-a");

    pending.resolve();
    await pending.promise;
    await Promise.resolve();
    await Promise.resolve();
    expect(useAccountStore.getState()).toMatchObject({
      switchingAccountIds: [], registrationStatuses: { "account-a": "unregistered" },
    });
  });

  it("does not switch again while an account transition is pending", async () => {
    const pendingA = deferred();
    vi.mocked(accountApi.unregister).mockReturnValue(pendingA.promise);
    useAccountStore.setState({ selectedAccountId: "account-a", registrationStatuses: { "account-a": "registered", "account-b": "unregistered" } });

    useAccountStore.getState().setSelectedAccountId("account-b");
    useAccountStore.getState().setSelectedAccountId("account-a");
    useAccountStore.getState().setSelectedAccountId("account-b");
    expect(accountApi.unregister).toHaveBeenCalledOnce();
    expect(useAccountStore.getState().selectedAccountId).toBe("account-b");
    expect(useAccountStore.getState().switchingAccountIds).toEqual(["account-a"]);

    pendingA.resolve();
    await pendingA.promise;
    await Promise.resolve(); await Promise.resolve();
    expect(useAccountStore.getState().switchingAccountIds).toEqual([]);
  });

  it("keeps failed unregister visibly unconfirmed and permits retry", async () => {
    const pending = deferred();
    vi.mocked(accountApi.unregister).mockReturnValue(pending.promise);
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => undefined);
    useAccountStore.setState({ selectedAccountId: "account-a", registrationStatuses: { "account-a": "registered" } });
    useAccountStore.getState().setSelectedAccountId("account-b");

    pending.reject(new Error("private backend text"));
    await pending.promise.catch(() => undefined);
    await Promise.resolve(); await Promise.resolve();
    expect(useAccountStore.getState().getStatus("account-a")).toBe("unregisterFailed");
    expect(useAccountStore.getState().switchingAccountIds).toEqual([]);
    expect(useAccountStore.getState().selectedAccountId).toBe("account-a");
    expect(settingsApi.patch).toHaveBeenLastCalledWith({ selectedAccountId: "account-a" });
    expect(JSON.stringify(consoleError.mock.calls)).not.toContain("private backend text");
    consoleError.mockRestore();
  });
});
