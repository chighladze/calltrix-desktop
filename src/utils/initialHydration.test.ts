import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import type { Account, AppSettings } from "../types";
import { accountApi, settingsApi } from "./api";
import { loadInitialAccounts, loadInitialSettings } from "./initialHydration";

const originalSelectAccount = useAccountStore.getState().setSelectedAccountId;
const settings = (selectedAccountId: string, doNotDisturb = false) =>
  ({ selectedAccountId, doNotDisturb }) as AppSettings;
const account = (id: string, enabled = true) =>
  ({ id, enabled }) as Account;

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}

beforeEach(() => {
  useAccountStore.setState({ accounts: [], selectedAccountId: null, setSelectedAccountId: originalSelectAccount });
  useAppStore.setState({ settings: null });
});

afterEach(() => {
  vi.restoreAllMocks();
  useAccountStore.setState({ accounts: [], selectedAccountId: null, setSelectedAccountId: originalSelectAccount });
  useAppStore.setState({ settings: null });
});

describe("initial app hydration", () => {
  it("does not replace a newer DND setting with a late initial settings read", async () => {
    const remote = deferred<AppSettings>();
    vi.spyOn(settingsApi, "get").mockReturnValue(remote.promise);
    const pending = loadInitialSettings(() => true);

    const savedDnd = settings("current", true);
    useAppStore.getState().setSettings(savedDnd);
    remote.resolve(settings("old", false));
    await pending;

    expect(useAppStore.getState().settings).toBe(savedDnd);
  });

  it("keeps a newer account list and selects from the latest settings", async () => {
    const remoteAccounts = deferred<Account[]>();
    const remoteSettings = deferred<AppSettings>();
    vi.spyOn(accountApi, "getAll").mockReturnValue(remoteAccounts.promise);
    vi.spyOn(settingsApi, "get").mockReturnValue(remoteSettings.promise);
    useAppStore.getState().setSettings(settings("old"));
    const selectAccount = vi.fn((id: string) => useAccountStore.setState({ selectedAccountId: id }));
    useAccountStore.setState({ setSelectedAccountId: selectAccount });
    const pending = loadInitialAccounts(() => true);

    const newerAccounts = [account("new")];
    useAccountStore.getState().setAccounts(newerAccounts);
    useAppStore.getState().setSettings(settings("new", true));
    remoteAccounts.resolve([account("old")]);
    remoteSettings.resolve(settings("old"));
    await pending;

    expect(useAccountStore.getState().accounts).toBe(newerAccounts);
    expect(selectAccount).toHaveBeenCalledOnce();
    expect(selectAccount).toHaveBeenCalledWith("new");
  });

  it("does not overwrite a manual selection or publish after unmount", async () => {
    const remoteAccounts = deferred<Account[]>();
    const remoteSettings = deferred<AppSettings>();
    vi.spyOn(accountApi, "getAll").mockReturnValue(remoteAccounts.promise);
    vi.spyOn(settingsApi, "get").mockReturnValue(remoteSettings.promise);
    const selectAccount = vi.fn();
    useAccountStore.setState({ setSelectedAccountId: selectAccount });
    const pending = loadInitialAccounts(() => true);
    useAccountStore.setState({ selectedAccountId: "manual" });
    remoteAccounts.resolve([account("remote")]);
    remoteSettings.resolve(settings("remote"));
    await pending;
    expect(useAccountStore.getState().selectedAccountId).toBe("manual");
    expect(selectAccount).not.toHaveBeenCalled();

    const secondAccounts = deferred<Account[]>();
    const secondSettings = deferred<AppSettings>();
    vi.spyOn(accountApi, "getAll").mockReturnValue(secondAccounts.promise);
    vi.spyOn(settingsApi, "get").mockReturnValue(secondSettings.promise);
    const disposed = loadInitialAccounts(() => false);
    secondAccounts.resolve([account("late")]);
    secondSettings.resolve(settings("late"));
    await disposed;
    expect(useAccountStore.getState().accounts).toEqual([account("remote")]);
    expect(useAccountStore.getState().selectedAccountId).toBe("manual");
  });
});
