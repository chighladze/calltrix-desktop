import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import { accountApi, settingsApi } from "./api";

/** Do not publish an initial read over a setting changed while it was pending. */
export async function loadInitialSettings(isCurrent: () => boolean): Promise<void> {
  const previous = useAppStore.getState().settings;
  const saved = await settingsApi.get();
  if (!isCurrent() || useAppStore.getState().settings !== previous) return;
  useAppStore.getState().setSettings(saved);
}

/** Resolve the initial selection against whichever account list is current now. */
export async function loadInitialAccounts(isCurrent: () => boolean): Promise<void> {
  const previousAccounts = useAccountStore.getState().accounts;
  const previousSelection = useAccountStore.getState().selectedAccountId;
  const previousSettings = useAppStore.getState().settings;
  const [loadedAccounts, loadedSettings] = await Promise.all([
    accountApi.getAll(),
    settingsApi.get(),
  ]);
  if (!isCurrent()) return;

  if (useAccountStore.getState().accounts === previousAccounts) {
    useAccountStore.getState().setAccounts(loadedAccounts);
  }
  const currentAccounts = useAccountStore.getState();
  if (currentAccounts.selectedAccountId !== previousSelection || currentAccounts.selectedAccountId) return;

  const currentSettings = useAppStore.getState().settings;
  const selectedId = currentSettings && currentSettings !== previousSettings
    ? currentSettings.selectedAccountId
    : loadedSettings.selectedAccountId;
  const pick = currentAccounts.accounts.find(account => account.id === selectedId)
    ?? currentAccounts.accounts.find(account => account.enabled)
    ?? currentAccounts.accounts[0];
  if (pick) currentAccounts.setSelectedAccountId(pick.id);
}
