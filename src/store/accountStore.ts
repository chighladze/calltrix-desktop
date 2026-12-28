import { create } from "zustand";
import type { Account, RegistrationStatus } from "../types";
import { accountApi, settingsApi } from "../utils/api";
import { registrationActionError, type RegistrationStatusAction } from "../utils/registrationStatusToggle";
import { HANDOVER_UNCONFIRMED, isStreamRegistrationError, unregisterFailureMessage } from "../utils/sipRegistration";
import { useAppStore } from "./appStore";

interface AccountStore {
  accounts: Account[];
  registrationStatuses: Record<string, RegistrationStatus>;
  unregisterFailureMessages: ReadonlyMap<string, string>;
  loading: boolean;
  switchingAccountIds: string[];
  pendingRegistrationActions: ReadonlyMap<string, RegistrationStatusAction>;

  selectedAccountId: string | null;

  setAccounts: (accounts: Account[]) => void;
  setSelectedAccountId: (id: string) => void;
  clearSelectedAccount: () => void;
  setLoading: (loading: boolean) => void;
  updateRegistrationStatus: (accountId: string, status: RegistrationStatus, message?: string) => void;
  applyRegistrationEvent: (accountId: string, status: string, message: string) => void;
  applyRegistrationSnapshot: (id: string, status: RegistrationStatus, before: RegistrationStatus | undefined) => void;
  runRegistrationCommand: (id: string, action: RegistrationStatusAction, execute: () => Promise<unknown>) => Promise<void>;
  getStatus: (accountId: string) => RegistrationStatus;
}

function setUnregisterFailure(
  messages: ReadonlyMap<string, string>, accountId: string, message?: string,
): ReadonlyMap<string, string> {
  if (messages.get(accountId) === message) return messages;
  const next = new Map(messages);
  if (message) next.set(accountId, message);
  else next.delete(accountId);
  return next;
}

export const useAccountStore = create<AccountStore>((set, get) => ({
  accounts: [],
  registrationStatuses: {},
  unregisterFailureMessages: new Map(),
  loading: false,
  switchingAccountIds: [],
  pendingRegistrationActions: new Map(),
  selectedAccountId: null,

  setAccounts: (accounts) => set(state => ({
    accounts,
    unregisterFailureMessages: new Map(
      [...state.unregisterFailureMessages].filter(([id]) => accounts.some(account => account.id === id)),
    ),
  })),
  setSelectedAccountId: (id) => {
    const previousId = get().selectedAccountId;
    if (!id || previousId === id || get().switchingAccountIds.length > 0) return;

    const shouldUnregister = Boolean(previousId && !get().switchingAccountIds.includes(previousId));
    set((state) => ({
      selectedAccountId: id,
      switchingAccountIds: shouldUnregister ? [...state.switchingAccountIds, previousId!] : state.switchingAccountIds,
      registrationStatuses: shouldUnregister
        ? { ...state.registrationStatuses, [previousId!]: "unregistering" }
        : state.registrationStatuses,
      unregisterFailureMessages: previousId
        ? setUnregisterFailure(state.unregisterFailureMessages, previousId)
        : state.unregisterFailureMessages,
    }));

    // Persist only the changed field. The settings API serializes this
    // read-modify-write with saves from every other component.
    settingsApi.patch({ selectedAccountId: id }).then((savedSettings) => {
      useAppStore.getState().setSettings(savedSettings);
    }).catch(() => console.error("Failed to save selected SIP account."));

    if (previousId && shouldUnregister) {
      void accountApi.unregister(previousId)
        .then(() => {
          if (get().getStatus(previousId) === "unregistering") {
            get().updateRegistrationStatus(previousId, "unregistered");
          }
        })
        .catch(() => {
          get().updateRegistrationStatus(previousId, "unregisterFailed");
          // Keep the account whose Offline state is unconfirmed selected so
          // its status control offers a direct retry before another account
          // can be connected.
          set({ selectedAccountId: previousId });
          void settingsApi.patch({ selectedAccountId: previousId })
            .then(savedSettings => useAppStore.getState().setSettings(savedSettings))
            .catch(() => console.error("Failed to restore selected SIP account."));
          console.error("Could not confirm SIP account disconnection.");
        })
        .finally(() => set((state) => ({
          switchingAccountIds: state.switchingAccountIds.filter(accountId => accountId !== previousId),
        })));
    }
  },
  clearSelectedAccount: () => set({ selectedAccountId: null }),
  setLoading: (loading) => set({ loading }),

  updateRegistrationStatus: (accountId, status, message) =>
    set(state => {
      // A command or poll can repeat the failure without the reason from its SIP event.
      let detail: string | undefined;
      if (status === "unregisterFailed") {
        detail = message === undefined ? state.unregisterFailureMessages.get(accountId) : unregisterFailureMessage(message);
      }
      return {
        registrationStatuses: { ...state.registrationStatuses, [accountId]: status },
        unregisterFailureMessages: setUnregisterFailure(state.unregisterFailureMessages, accountId, detail),
      };
    }),

  applyRegistrationEvent: (accountId, status, message) => {
    switch (status) {
      case "error":
        get().updateRegistrationStatus(accountId, { error: { message: message || "Unknown error" } });
        break;
      case "unregistered":
      case "unregistering":
      case "unregisterFailed":
      case "registering":
      case "registered":
        get().updateRegistrationStatus(accountId, status, message);
    }
  },

  applyRegistrationSnapshot: (id, status, before) => {
    const state = get();
    const current = state.registrationStatuses[id];
    // A slow startup read must not replace a newer event or command result.
    if (current !== before || current === status) return;
    const intent = state.pendingRegistrationActions.get(id);
    // An offline snapshot has no failure details. Keep the reason until the
    // operator retries, edits the account or receives a new registration event.
    if (status === "unregistered" && (intent === "go-online" || isStreamRegistrationError(current) ||
      (typeof current === "object" && current.error.message === HANDOVER_UNCONFIRMED))) return;
    if (status === "registered" && (intent === "go-offline" || state.switchingAccountIds.includes(id))) return;
    state.updateRegistrationStatus(id, status);
  },
  runRegistrationCommand: async (id, action, execute) => {
    if (get().pendingRegistrationActions.has(id) || get().switchingAccountIds.includes(id)) return;
    set(state => ({
      pendingRegistrationActions: new Map(state.pendingRegistrationActions).set(id, action),
      unregisterFailureMessages: setUnregisterFailure(state.unregisterFailureMessages, id),
    }));
    try {
      await execute();
    } catch (error) {
      if (action === "go-offline") {
        set(state => {
          const status = state.registrationStatuses[id];
          if (status !== "registered" && status !== "unregistering" && status !== "unregisterFailed") return state;
          if (state.unregisterFailureMessages.has(id)) return state;
          return {
            unregisterFailureMessages: setUnregisterFailure(
              state.unregisterFailureMessages, id, registrationActionError(action, error),
            ),
          };
        });
      }
      throw error;
    } finally {
      set(state => {
        const pendingRegistrationActions = new Map(state.pendingRegistrationActions);
        pendingRegistrationActions.delete(id);
        return { pendingRegistrationActions };
      });
    }
  },

  getStatus: (accountId) =>
    get().registrationStatuses[accountId] ?? "unregistered",
}));
