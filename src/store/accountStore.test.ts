import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AppSettings } from "../types";
import { accountApi, settingsApi } from "../utils/api";
import { getDialerReadiness } from "../utils/dialerReadiness";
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
    for (const raw of ["SIP 403 private detail", "private SIP 503", "SIP 200", "SIP 700", "Auth challenge missing: secret"]) {
      store.applyRegistrationEvent("a", "unregistering", "");
      store.applyRegistrationEvent("a", "unregisterFailed", raw);
      expect(store.getStatus("a")).toBe("unregisterFailed");
      expect(detail()).toBeUndefined();
    }
    store.applyRegistrationEvent("a", "unregisterFailed", "Registrar did not confirm removal of this binding");
    expect(detail()).toContain("still lists");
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
