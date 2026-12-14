import { create } from "zustand";

interface AccountEditorGuardState {
  dirty: boolean;
  saving: boolean;
  setAccountEditorGuard: (dirty: boolean, saving: boolean) => void;
}

export const useAccountEditorGuardStore = create<AccountEditorGuardState>((set) => ({
  dirty: false,
  saving: false,
  setAccountEditorGuard: (dirty, saving) => set({ dirty, saving }),
}));
