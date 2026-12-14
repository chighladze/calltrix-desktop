import { create } from "zustand";
import type { AppSettings } from "../types";
import { WINDOWS_ALPHA_CAPABILITIES } from "../utils/productCapabilities";

interface AppStore {
  // State
  settings: AppSettings | null;
  isLoading: boolean;
  activeTab: "dialer" | "contacts" | "history" | "settings";
  videoAvailable: boolean;

  // Actions
  setSettings: (settings: AppSettings) => void;
  setLoading: (loading: boolean) => void;
  setActiveTab: (tab: AppStore["activeTab"]) => void;
  checkVideoAvailable: () => Promise<void>;
}

async function detectCamera(): Promise<boolean> {
  try {
    if (!navigator.mediaDevices?.enumerateDevices) return false;
    const devices = await navigator.mediaDevices.enumerateDevices();
    return devices.some((d) => d.kind === "videoinput");
  } catch {
    return false;
  }
}

export const useAppStore = create<AppStore>((set) => ({
  settings: null,
  isLoading: false,
  activeTab: "dialer",
  videoAvailable: false,

  setSettings: (settings) => set({ settings }),
  setLoading: (isLoading) => set({ isLoading }),
  setActiveTab: (activeTab) => set({ activeTab }),
  checkVideoAvailable: async () => {
    const available = WINDOWS_ALPHA_CAPABILITIES.videoCalls
      ? await detectCamera()
      : false;
    set({ videoAvailable: available });
  },
}));
