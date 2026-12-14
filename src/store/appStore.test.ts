import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "./appStore";

describe("useAppStore", () => {
  beforeEach(() => {
    useAppStore.setState({
      settings: null,
      isLoading: false,
      activeTab: "dialer",
    });
  });

  it("updates loading state", () => {
    useAppStore.getState().setLoading(true);
    expect(useAppStore.getState().isLoading).toBe(true);
  });

  it("updates active tab", () => {
    useAppStore.getState().setActiveTab("settings");
    expect(useAppStore.getState().activeTab).toBe("settings");
  });
});
