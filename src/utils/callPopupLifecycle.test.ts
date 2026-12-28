import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const {
  reportLifecycleMock,
  invokeMock,
  listenMock,
  getCurrentWebviewWindowMock,
} = vi.hoisted(() => ({
  reportLifecycleMock: vi.fn(),
  invokeMock: vi.fn(),
  listenMock: vi.fn(),
  getCurrentWebviewWindowMock: vi.fn(),
}));

vi.mock("./api", async importOriginal => {
  const { windowApi } = await importOriginal<typeof import("./api")>();
  return { windowApi: { ...windowApi, reportCallPopupLifecycle: reportLifecycleMock } };
});

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: getCurrentWebviewWindowMock,
}));
vi.mock("@tauri-apps/api/core", async importOriginal => ({
  ...await importOriginal<typeof import("@tauri-apps/api/core")>(), invoke: invokeMock,
}));
vi.mock("@tauri-apps/api/event", async importOriginal => ({
  ...await importOriginal<typeof import("@tauri-apps/api/event")>(), listen: listenMock,
}));

import {
  closeIncomingCallPopupReliably,
  getIncomingCallIdForPopupLabel,
  getCallPopupKindForLabel,
  getOpenIncomingCallPopups,
  installCallPopupErrorForwarding,
  isExpectedCallPopupRoute,
  notifyCallPopupReady,
  notifyCallPopupRuntimeError,
  type ClosableCallPopupWindow,
  type IncomingCallPopupRuntime,
} from "./callPopupLifecycle";

function installTauriWindow(hash: string) {
  const listeners = new Map<string, Set<() => void>>();
  const addEventListener = vi.fn((eventName: string, handler: () => void) => {
    const handlers = listeners.get(eventName) ?? new Set<() => void>();
    handlers.add(handler);
    listeners.set(eventName, handlers);
  });
  const removeEventListener = vi.fn((eventName: string, handler: () => void) => {
    listeners.get(eventName)?.delete(handler);
  });

  vi.stubGlobal("window", {
    __TAURI_INTERNALS__: {},
    location: { hash },
    addEventListener,
    removeEventListener,
  });

  return {
    addEventListener,
    removeEventListener,
    dispatch(eventName: string) {
      listeners.get(eventName)?.forEach((handler) => handler());
    },
  };
}

describe("call popup lifecycle identity", () => {
  beforeEach(() => {
    reportLifecycleMock.mockReset();
    reportLifecycleMock.mockResolvedValue(undefined);
    invokeMock.mockReset().mockResolvedValue([]);
    listenMock.mockReset().mockResolvedValue(() => {});
    getCurrentWebviewWindowMock.mockReset();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("accepts only numeric call popup labels", () => {
    expect(getCallPopupKindForLabel("incoming-call-42")).toBe("incomingCall");
    expect(getCallPopupKindForLabel("unrelated-7")).toBeNull();
    expect(getCallPopupKindForLabel("incoming-call-")).toBeNull();
    expect(getCallPopupKindForLabel("incoming-call-4x")).toBeNull();
    expect(getCallPopupKindForLabel("main")).toBeNull();
    expect(getIncomingCallIdForPopupLabel("incoming-call-42")).toBe(42);
    expect(getIncomingCallIdForPopupLabel("incoming-call-0")).toBeNull();
    expect(getIncomingCallIdForPopupLabel("incoming-call-4x")).toBeNull();
    expect(getIncomingCallIdForPopupLabel("incoming-call-042")).toBeNull();
    expect(getIncomingCallIdForPopupLabel("incoming-call-4294967296")).toBeNull();
    expect(getIncomingCallIdForPopupLabel("incoming-call-4294967295")).toBe(4294967295);
  });

  it.each(["window_label", "windowLabel"])("finds top-level popups with %s without targeting child views", async key => {
    vi.useFakeTimers();
    vi.stubGlobal("window", { __TAURI_INTERNALS__: { invoke: invokeMock } });
    const label = "incoming-call-42";
    let open = true;
    invokeMock.mockImplementation(async (command, args) => {
      if (command === "plugin:webview|get_all_webviews") return [
        { label: "main", [key]: "main" },
        { label: "incoming-call-8", [key]: "main" },
        { label: "child", [key]: label },
        ...(open ? [{ label, [key]: label }] : []),
      ];
      if (command === "plugin:window|close" && args.label === label) open = false;
    });
    const windows = await getOpenIncomingCallPopups();
    expect(windows.size).toBe(1);
    expect(windows.get(42)?.label).toBe(label);
    await windows.get(42)!.onMoved(vi.fn());
    expect(listenMock).toHaveBeenCalledWith("tauri://move", expect.any(Function), {
      target: { kind: "Window", label },
    });
    const mismatchClose = closeIncomingCallPopupReliably(8);
    await vi.runAllTimersAsync();
    expect(await mismatchClose).toBe(true);
    expect(invokeMock.mock.calls.every(([name]) => name === "plugin:webview|get_all_webviews")).toBe(true);
    await expect(closeIncomingCallPopupReliably(42)).resolves.toBe(true);
    expect(invokeMock.mock.calls.filter(([name]) => name !== "plugin:webview|get_all_webviews"))
      .toEqual([["plugin:window|close", { label }]]);
  });

  it.each([
    { label: "incoming-call-42" },
    { label: "incoming-call-42", window_label: "main", windowLabel: "incoming-call-42" },
  ])("treats a missing or conflicting parent identity as a failed lookup", async row => {
    invokeMock.mockResolvedValue([row]);
    await expect(getOpenIncomingCallPopups()).rejects.toThrow("Invalid incoming window identity");
    expect(invokeMock).toHaveBeenCalledOnce();
    expect(invokeMock).toHaveBeenCalledWith("plugin:webview|get_all_webviews");
  });

  it("requires the popup label kind to match its hash route", () => {
    expect(isExpectedCallPopupRoute("incomingCall", "#/incoming-call?callId=42")).toBe(true);
    expect(isExpectedCallPopupRoute("incomingCall", "#/settings?callId=42")).toBe(false);
    expect(isExpectedCallPopupRoute("incomingCall", "#/settings")).toBe(false);
  });

  it("reports readiness without supplying caller identity or an event target", () => {
    installTauriWindow("#/incoming-call?callId=42");
    getCurrentWebviewWindowMock.mockReturnValue({ label: "incoming-call-42" });

    notifyCallPopupReady("incomingCall");

    expect(reportLifecycleMock.mock.calls).toEqual([["ready"]]);
  });

  it("reports only a fixed invalid-route reason when identity and route disagree", () => {
    installTauriWindow("#/settings?callId=42");
    getCurrentWebviewWindowMock.mockReturnValue({ label: "incoming-call-42" });

    notifyCallPopupReady("incomingCall");

    expect(reportLifecycleMock.mock.calls).toEqual([["invalid_route"]]);
  });

  it("ignores non-popup windows", () => {
    installTauriWindow("#/incoming-call?callId=42");
    getCurrentWebviewWindowMock.mockReturnValue({ label: "main" });

    notifyCallPopupReady("incomingCall");

    expect(reportLifecycleMock).not.toHaveBeenCalled();
  });

  it("reports a caught React failure through the same fixed native status", () => {
    installTauriWindow("#/incoming-call?callId=42");
    getCurrentWebviewWindowMock.mockReturnValue({ label: "incoming-call-42" });

    notifyCallPopupRuntimeError();

    expect(reportLifecycleMock.mock.calls).toEqual([["runtime_error"]]);
  });

  it("contains reporting failures so the hidden-window readiness timeout can recover", async () => {
    installTauriWindow("#/incoming-call?callId=42");
    getCurrentWebviewWindowMock.mockReturnValue({ label: "incoming-call-42" });
    reportLifecycleMock.mockRejectedValue(new Error("IPC unavailable"));

    expect(() => notifyCallPopupReady("incomingCall")).not.toThrow();
    expect(() => notifyCallPopupRuntimeError()).not.toThrow();
    await Promise.resolve();
    expect(reportLifecycleMock.mock.calls).toEqual([["ready"], ["runtime_error"]]);
  });

  it("does not block application bootstrap when Tauri window metadata is unavailable", () => {
    installTauriWindow("#/incoming-call?callId=42");
    getCurrentWebviewWindowMock.mockImplementation(() => {
      throw new Error("metadata unavailable");
    });

    expect(() => notifyCallPopupReady("incomingCall")).not.toThrow();
    expect(() => installCallPopupErrorForwarding()).not.toThrow();
    expect(reportLifecycleMock).not.toHaveBeenCalled();
  });

  it("forwards each frontend error reason once and removes its listeners", () => {
    const browser = installTauriWindow("#/incoming-call?callId=7");
    getCurrentWebviewWindowMock.mockReturnValue({ label: "incoming-call-7" });

    const cleanup = installCallPopupErrorForwarding();
    browser.dispatch("error");
    browser.dispatch("error");
    browser.dispatch("unhandledrejection");

    expect(reportLifecycleMock).toHaveBeenCalledTimes(2);
    expect(reportLifecycleMock.mock.calls).toEqual([["runtime_error"], ["unhandled_rejection"]]);

    cleanup();
    expect(browser.addEventListener).toHaveBeenCalledTimes(2);
    expect(browser.removeEventListener).toHaveBeenCalledTimes(2);
    browser.dispatch("error");
    expect(reportLifecycleMock).toHaveBeenCalledTimes(2);
  });
});

function incomingPopupRuntime(
  getByLabel: IncomingCallPopupRuntime["getByLabel"],
  getAll: IncomingCallPopupRuntime["getAll"] = async () => [],
  delay: IncomingCallPopupRuntime["delay"] = async () => undefined,
): IncomingCallPopupRuntime {
  return { getByLabel, getAll, delay };
}

describe("incoming call popup termination", () => {
  it("discovers only valid incoming-call windows", async () => {
    const incoming = {
      label: "incoming-call-42",
      onMoved: vi.fn(),
      close: vi.fn(async () => undefined),
    };
    const unrelated = {
      label: "other-window-42",
      onMoved: vi.fn(),
      close: vi.fn(async () => undefined),
    };
    const runtime = incomingPopupRuntime(
      async () => null,
      async () => [incoming, unrelated],
    );

    await expect(getOpenIncomingCallPopups(runtime)).resolves.toEqual(
      new Map([[42, incoming]]),
    );
  });

  it("sends one close when a fresh Tauri handle refers to the same native window", async () => {
    const close = vi.fn(async () => {});
    const tracked = { label: "incoming-call-42", close };
    const getByLabel = vi.fn<IncomingCallPopupRuntime["getByLabel"]>()
      .mockResolvedValueOnce({ ...tracked })
      .mockResolvedValueOnce(null);
    await expect(closeIncomingCallPopupReliably(42, tracked, incomingPopupRuntime(getByLabel))).resolves.toBe(true);
    expect(close).toHaveBeenCalledOnce();
    expect(getByLabel).toHaveBeenCalledTimes(2);
  });

  it("never closes a tracked handle belonging to another call", async () => {
    const unrelated = { label: "incoming-call-43", close: vi.fn() };
    await closeIncomingCallPopupReliably(42, unrelated, incomingPopupRuntime(async () => null));
    expect(unrelated.close).not.toHaveBeenCalled();
  });

  it("retries when termination arrives before native popup creation", async () => {
    let popupExists = false;
    const popup: ClosableCallPopupWindow = {
      label: "incoming-call-42",
      close: vi.fn(async () => {
        popupExists = false;
      }),
    };
    const runtime = incomingPopupRuntime(
      vi.fn(async () => (popupExists ? popup : null)),
      async () => [],
      vi.fn(async () => {
        popupExists = true;
      }),
    );

    await expect(closeIncomingCallPopupReliably(42, null, runtime)).resolves.toBe(true);
    expect(popup.close).toHaveBeenCalledOnce();
  });

  it("keeps the tracked reference until a later close attempt succeeds", async () => {
    let popupExists = true;
    const close = vi
      .fn<ClosableCallPopupWindow["close"]>()
      .mockRejectedValueOnce(new Error("not created yet"))
      .mockImplementationOnce(async () => {
        popupExists = false;
      });
    const popup: ClosableCallPopupWindow = {
      label: "incoming-call-7",
      close,
    };
    const runtime = incomingPopupRuntime(async () => (popupExists ? popup : null));

    await expect(closeIncomingCallPopupReliably(7, popup, runtime)).resolves.toBe(true);
    expect(close).toHaveBeenCalledTimes(2);
  });

  it("reports failure when the popup remains addressable after bounded retries", async () => {
    const popup: ClosableCallPopupWindow = {
      label: "incoming-call-9",
      close: vi.fn(async () => {
        throw new Error("close rejected");
      }),
    };
    const runtime = incomingPopupRuntime(async () => popup);

    await expect(closeIncomingCallPopupReliably(9, popup, runtime)).resolves.toBe(false);
    expect(popup.close).toHaveBeenCalledTimes(6);
  });
});
