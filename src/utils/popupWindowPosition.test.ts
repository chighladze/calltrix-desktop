import { PhysicalPosition } from "@tauri-apps/api/dpi";
import type { Event } from "@tauri-apps/api/event";
import type { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { afterEach, describe, expect, it, vi } from "vitest";
import { windowApi } from "./api";
import type {
  CallPopupErrorPayload,
  CallPopupReadyPayload,
} from "./callPopupLifecycle";
import {
  createPositionedPopup,
  INCOMING_CALL_POPUP_POSITION_KEYS,
  persistPopupPositionOnMove,
  readStoredPopupPosition,
  recheckIncomingPopupPosition,
  stopTrackingPopupMoves,
  type PositionedPopupRuntime,
} from "./popupWindowPosition";

class MemoryStorage {
  private readonly values = new Map<string, string>();

  getItem(key: string): string | null {
    return this.values.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.values.set(key, value);
  }
}

type MoveHandler = Parameters<WebviewWindow["onMoved"]>[0];

function popupMoveHarness() {
  let moveHandler: MoveHandler | null = null;
  const popup: Pick<WebviewWindow, "label" | "onMoved"> = {
    label: "incoming-call-42",
    onMoved: async (handler) => {
      moveHandler = handler;
      return () => undefined;
    },
  };

  return {
    popup,
    move(x: number, y: number) {
      if (!moveHandler) {
        throw new Error("Move listener was not attached");
      }
      moveHandler({ event: "tauri://move", id: 1, payload: new PhysicalPosition(x, y) });
    },
  };
}

function positionedPopupHarness() {
  const onceHandlers = new Map<string, (event: Event<unknown>) => void>();
  const timers = new Map<number, () => void>();
  const unlistenReady = vi.fn();
  const unlistenError = vi.fn();
  let readyHandler: ((payload: CallPopupReadyPayload) => void) | null = null;
  let errorHandler: ((payload: CallPopupErrorPayload) => void) | null = null;
  let nextTimerId = 1;

  const popup = {
    once: vi.fn(async (eventName: string, handler: (event: Event<unknown>) => void) => {
      onceHandlers.set(eventName, handler);
      return () => undefined;
    }),
    onMoved: vi.fn(async () => () => undefined),
    show: vi.fn(async () => undefined),
    setFocus: vi.fn(async () => undefined),
    close: vi.fn(async () => undefined),
  } as unknown as WebviewWindow;
  const runtime: PositionedPopupRuntime = {
    createWindow: vi.fn(() => popup),
    placeCallPopup: vi.fn(async () => ({ x: 900, y: 120 })),
    listenForReady: vi.fn(async (handler) => {
      readyHandler = handler;
      return unlistenReady;
    }),
    listenForError: vi.fn(async (handler) => {
      errorHandler = handler;
      return unlistenError;
    }),
    setTimer: vi.fn((handler) => {
      const id = nextTimerId++;
      timers.set(id, handler);
      return id as unknown as ReturnType<typeof setTimeout>;
    }),
    clearTimer: vi.fn((timer) => {
      timers.delete(timer as unknown as number);
    }),
  };

  return {
    popup,
    runtime,
    unlistenReady,
    unlistenError,
    triggerWindowEvent(eventName: string) {
      const handler = onceHandlers.get(eventName);
      if (!handler) {
        throw new Error(`Listener not attached: ${eventName}`);
      }
      handler({ event: eventName, id: 1, payload: null });
    },
    triggerReady(payload: CallPopupReadyPayload = {
      label: "incoming-call-42",
      kind: "incomingCall",
    }) {
      if (!readyHandler) {
        throw new Error("Ready listener was not attached");
      }
      readyHandler(payload);
    },
    triggerError(payload: CallPopupErrorPayload = {
      label: "incoming-call-42",
      kind: "incomingCall",
      reason: "runtime_error",
    }) {
      if (!errorHandler) {
        throw new Error("Error listener was not attached");
      }
      errorHandler(payload);
    },
    runReadinessTimers() {
      const pending = [...timers.values()];
      timers.clear();
      pending.forEach((handler) => handler());
    },
  };
}

function createIncomingPopup(
  runtime: PositionedPopupRuntime,
  onError?: () => void,
  onReady?: () => void,
  shouldPresent?: (alreadyPlaced: boolean) => boolean,
  onInline = vi.fn(),
  bringMainToFront = true,
) {
  return createPositionedPopup({
    shouldPresent,
    label: "incoming-call-42",
    windowOptions: {
      url: "index.html#/incoming-call?callId=42",
      width: 320,
      height: 430,
      focus: true,
      visible: true,
    },
    positionKeys: INCOMING_CALL_POPUP_POSITION_KEYS,
    kind: "incomingCall",
    bringMainToFront,
    description: "incoming call popup",
    onError,
    onReady,
    onInline,
    readinessTimeoutMs: 100,
  }, runtime);
}

describe("popup window position persistence", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("reads only a complete pair of finite physical integer coordinates", () => {
    const storage = new MemoryStorage();
    storage.setItem(INCOMING_CALL_POPUP_POSITION_KEYS.x, "-1280");
    storage.setItem(INCOMING_CALL_POPUP_POSITION_KEYS.y, "42");
    expect(readStoredPopupPosition(INCOMING_CALL_POPUP_POSITION_KEYS, storage)).toEqual({
      x: -1280,
      y: 42,
    });

    storage.setItem(INCOMING_CALL_POPUP_POSITION_KEYS.x, "12px");
    expect(readStoredPopupPosition(INCOMING_CALL_POPUP_POSITION_KEYS, storage)).toBeNull();

    storage.setItem(INCOMING_CALL_POPUP_POSITION_KEYS.x, "2147483648");
    expect(readStoredPopupPosition(INCOMING_CALL_POPUP_POSITION_KEYS, storage)).toBeNull();
  });


  it("ignores the initial programmatic move and saves the operator's next move", () => {
    const storage = new MemoryStorage();
    const harness = popupMoveHarness();
    persistPopupPositionOnMove(
      harness.popup,
      INCOMING_CALL_POPUP_POSITION_KEYS,
      "incoming call popup",
      { x: 900, y: 120 },
      storage,
    );

    harness.move(901, 119);
    expect(readStoredPopupPosition(INCOMING_CALL_POPUP_POSITION_KEYS, storage)).toBeNull();

    harness.move(740.6, 205.4);
    expect(readStoredPopupPosition(INCOMING_CALL_POPUP_POSITION_KEYS, storage)).toEqual({
      x: 741,
      y: 205,
    });
  });

  it("disposes a late move listener and ignores its events after the popup is released", async () => {
    const storage = new MemoryStorage();
    const unlisten = vi.fn();
    let move!: MoveHandler;
    const popup = {
      onMoved: async (handler: MoveHandler) => {
        move = handler;
        return unlisten;
      },
    };
    persistPopupPositionOnMove(popup, INCOMING_CALL_POPUP_POSITION_KEYS, "incoming", null, storage);
    stopTrackingPopupMoves(popup);
    move({ event: "tauri://move", id: 1, payload: new PhysicalPosition(120, 75) });
    await Promise.resolve();
    expect(unlisten).toHaveBeenCalledOnce();
    expect(readStoredPopupPosition(INCOMING_CALL_POPUP_POSITION_KEYS, storage)).toBeNull();
  });

  it("keeps cleanup safe when a destroyed WebView rejects listener removal", async () => {
    const unlisten = vi.fn(() => { throw new Error("window already closed"); });
    const popup = { onMoved: async () => unlisten };
    persistPopupPositionOnMove(popup, INCOMING_CALL_POPUP_POSITION_KEYS, "incoming");
    await Promise.resolve();
    expect(() => stopTrackingPopupMoves(popup)).not.toThrow();
    stopTrackingPopupMoves(popup);
    expect(unlisten).toHaveBeenCalledOnce();
  });

  it("keeps the popup hidden until native creation and React readiness are both confirmed", async () => {
    const harness = positionedPopupHarness();
    const onReady = vi.fn();
    const shouldPresent = vi.fn(() => true);
    await createIncomingPopup(harness.runtime, undefined, onReady, shouldPresent);

    expect(harness.runtime.createWindow).toHaveBeenCalledWith(
      "incoming-call-42",
      expect.objectContaining({
        url: "index.html#/incoming-call?callId=42",
        center: false,
        focus: false,
        visible: false,
      }),
    );

    harness.triggerWindowEvent("tauri://created");
    expect(harness.runtime.placeCallPopup).not.toHaveBeenCalled();

    harness.triggerReady();
    await vi.waitFor(() => {
      expect(harness.runtime.placeCallPopup).toHaveBeenCalledWith({
        label: "incoming-call-42",
        kind: "incomingCall",
        savedPosition: null,
        randomize: false,
        focus: true,
        bringMainToFront: true,
      });
      expect(harness.popup.onMoved).toHaveBeenCalledTimes(1);
      expect(onReady).toHaveBeenCalledTimes(1);
    });
    expect(shouldPresent.mock.calls).toEqual([[false], [true]]);
    expect(harness.unlistenReady).toHaveBeenCalledTimes(1);
    expect(harness.unlistenError).toHaveBeenCalledTimes(1);
  });

  it("shows a ready incoming window without stealing focus when bring-to-front is off", async () => {
    const harness = positionedPopupHarness();
    await createIncomingPopup(harness.runtime, undefined, undefined, undefined, undefined, false);
    harness.triggerWindowEvent("tauri://created");
    harness.triggerReady();
    await vi.waitFor(() => {
      expect(harness.runtime.placeCallPopup).toHaveBeenCalledWith(expect.objectContaining({
        focus: false, bringMainToFront: false,
      }));
    });
  });

  it("retains manual placement across a native correction after resizing the main window", async () => {
    const harness = popupMoveHarness();
    const storage = new MemoryStorage();
    persistPopupPositionOnMove(harness.popup, INCOMING_CALL_POPUP_POSITION_KEYS, "incoming", null, storage);
    harness.move(100, 200);
    const place = vi.spyOn(windowApi, "placeCallPopup").mockImplementationOnce(async () => {
      harness.move(320, 210);
      return { x: 320, y: 210 };
    });
    await recheckIncomingPopupPosition(harness.popup);
    harness.move(320, 210);
    expect(place).toHaveBeenCalledWith({
      label: "incoming-call-42", kind: "incomingCall", savedPosition: null,
      randomize: false, focus: false, bringMainToFront: false,
    });
    expect(readStoredPopupPosition(INCOMING_CALL_POPUP_POSITION_KEYS, storage)).toEqual({ x: 100, y: 200 });
    harness.move(600, 410);
    expect(readStoredPopupPosition(INCOMING_CALL_POPUP_POSITION_KEYS, storage)).toEqual({ x: 600, y: 410 });
  });

  it("supports React readiness arriving before the native-created event", async () => {
    const harness = positionedPopupHarness();
    await createIncomingPopup(harness.runtime);

    harness.triggerReady();
    expect(harness.runtime.placeCallPopup).not.toHaveBeenCalled();
    harness.triggerWindowEvent("tauri://created");

    await vi.waitFor(() => {
      expect(harness.runtime.placeCallPopup).toHaveBeenCalledTimes(1);
    });
  });

  it("reuses the hidden window when a display change briefly prevents placement", async () => {
    const harness = positionedPopupHarness();
    vi.mocked(harness.runtime.placeCallPopup).mockResolvedValueOnce(null);
    const onReady = vi.fn();
    const onInline = vi.fn();
    await createIncomingPopup(harness.runtime, undefined, onReady, undefined, onInline);
    harness.triggerWindowEvent("tauri://created");
    harness.triggerReady();
    await Promise.resolve();
    expect(harness.runtime.setTimer).toHaveBeenLastCalledWith(expect.any(Function), 250);
    expect(harness.runtime.placeCallPopup).toHaveBeenCalledOnce();
    harness.runReadinessTimers();
    await vi.waitFor(() => expect(onReady).toHaveBeenCalledOnce());
    expect(harness.runtime.createWindow).toHaveBeenCalledOnce();
    expect(harness.runtime.placeCallPopup).toHaveBeenCalledTimes(2);
    expect(harness.runtime.placeCallPopup).toHaveBeenLastCalledWith(expect.objectContaining({
      label: "incoming-call-42", focus: false, bringMainToFront: false,
    }));
    expect(onInline).not.toHaveBeenCalled();
    expect(harness.popup.close).not.toHaveBeenCalled();
  });

  it.each(["destroyed", "ended"] as const)("cancels delayed placement when %s", async reason => {
    const harness = positionedPopupHarness();
    vi.mocked(harness.runtime.placeCallPopup).mockResolvedValueOnce(null);
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const onError = vi.fn();
    const onReady = vi.fn();
    const onInline = vi.fn();
    let live = true;
    await createIncomingPopup(harness.runtime, onError, onReady, () => live, onInline);
    harness.triggerWindowEvent("tauri://created");
    harness.triggerReady();
    await Promise.resolve();
    if (reason === "destroyed") harness.triggerWindowEvent("tauri://destroyed");
    else live = false;
    harness.runReadinessTimers();
    await Promise.resolve();
    expect(harness.runtime.placeCallPopup).toHaveBeenCalledOnce();
    expect(onInline).not.toHaveBeenCalled();
    expect(onReady).not.toHaveBeenCalled();
    expect(onError).toHaveBeenCalledTimes(reason === "destroyed" ? 1 : 0);
    expect(harness.popup.close).toHaveBeenCalledTimes(reason === "destroyed" ? 0 : 1);
  });

  it("hands off a call if the same hidden window still cannot fit after one retry", async () => {
    const harness = positionedPopupHarness();
    vi.mocked(harness.runtime.placeCallPopup).mockResolvedValue(null);
    const onError = vi.fn();
    const onReady = vi.fn();
    const onInline = vi.fn();
    await createIncomingPopup(harness.runtime, onError, onReady, undefined, onInline);
    harness.triggerWindowEvent("tauri://created");
    harness.triggerReady();
    await Promise.resolve();
    expect(onInline).not.toHaveBeenCalled();
    harness.runReadinessTimers();
    await vi.waitFor(() => expect(harness.popup.close).toHaveBeenCalledOnce());
    harness.triggerWindowEvent("tauri://destroyed");

    expect(harness.runtime.placeCallPopup).toHaveBeenCalledTimes(2);
    expect(onInline).toHaveBeenCalledOnce();
    expect(harness.popup.show).not.toHaveBeenCalled();
    expect(harness.popup.setFocus).not.toHaveBeenCalled();
    expect(harness.popup.onMoved).not.toHaveBeenCalled();
    expect(onReady).not.toHaveBeenCalled();
    expect(onError).not.toHaveBeenCalled();
  });

  it("never presents a call that ended while its hidden window was loading", async () => {
    const harness = positionedPopupHarness();
    let live = true;
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await createIncomingPopup(harness.runtime, undefined, undefined, () => live);
    harness.triggerWindowEvent("tauri://created");
    live = false;
    harness.triggerReady();
    await vi.waitFor(() => expect(harness.popup.close).toHaveBeenCalledOnce());
    expect(harness.runtime.placeCallPopup).not.toHaveBeenCalled();
    expect(harness.popup.show).not.toHaveBeenCalled();
  });

  it("cleans readiness listeners when WebView construction throws", async () => {
    const harness = positionedPopupHarness();
    const onError = vi.fn();
    vi.mocked(harness.runtime.createWindow).mockImplementationOnce(() => {
      throw new Error("construction failed");
    });

    await expect(createIncomingPopup(harness.runtime, onError)).rejects.toThrow(
      "Unable to create incoming call popup",
    );

    expect(harness.unlistenReady).toHaveBeenCalledTimes(1);
    expect(harness.unlistenError).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledTimes(1);
  });

  it("never closes a window by label when native creation rejects a duplicate", async () => {
    const harness = positionedPopupHarness();
    const onError = vi.fn();
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await createIncomingPopup(harness.runtime, onError);
    harness.triggerWindowEvent("tauri://error");
    harness.runReadinessTimers();
    await vi.waitFor(() => expect(onError).toHaveBeenCalledOnce());
    expect(harness.popup.close).not.toHaveBeenCalled();
    expect(harness.runtime.placeCallPopup).not.toHaveBeenCalled();
  });

  it("closes an unready popup and reports the timeout without showing it", async () => {
    const harness = positionedPopupHarness();
    const onError = vi.fn();
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await createIncomingPopup(harness.runtime, onError);

    harness.triggerWindowEvent("tauri://created");
    harness.runReadinessTimers();

    await vi.waitFor(() => {
      expect(harness.popup.close).toHaveBeenCalledTimes(1);
      expect(onError).toHaveBeenCalledTimes(1);
    });
    expect(harness.runtime.placeCallPopup).not.toHaveBeenCalled();
    expect(harness.popup.show).not.toHaveBeenCalled();
  });

  it("reports destruction before readiness so the caller can retry", async () => {
    const harness = positionedPopupHarness();
    const onError = vi.fn();
    const onReady = vi.fn();
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await createIncomingPopup(harness.runtime, onError, onReady);

    harness.triggerWindowEvent("tauri://created");
    harness.triggerWindowEvent("tauri://destroyed");
    harness.runReadinessTimers();

    await vi.waitFor(() => {
      expect(onError).toHaveBeenCalledOnce();
      expect(harness.popup.close).not.toHaveBeenCalled();
    });
    expect(onReady).not.toHaveBeenCalled();
    expect(harness.runtime.placeCallPopup).not.toHaveBeenCalled();
  });

  it("does not treat normal destruction after readiness as a failed creation", async () => {
    const harness = positionedPopupHarness();
    const onError = vi.fn();
    const onReady = vi.fn();
    await createIncomingPopup(harness.runtime, onError, onReady);
    harness.triggerWindowEvent("tauri://created");
    harness.triggerReady();
    await vi.waitFor(() => expect(onReady).toHaveBeenCalledOnce());

    harness.triggerWindowEvent("tauri://destroyed");
    expect(onError).not.toHaveBeenCalled();
    expect(harness.popup.close).not.toHaveBeenCalled();
  });

  it("does not report ready when destruction interrupts native placement", async () => {
    const harness = positionedPopupHarness();
    let finishPlacement!: (position: { x: number; y: number }) => void;
    vi.mocked(harness.runtime.placeCallPopup).mockReturnValueOnce(new Promise(resolve => {
      finishPlacement = resolve;
    }));
    const onError = vi.fn();
    const onReady = vi.fn();
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await createIncomingPopup(harness.runtime, onError, onReady);
    harness.triggerWindowEvent("tauri://created");
    harness.triggerReady();
    expect(harness.runtime.placeCallPopup).toHaveBeenCalledOnce();

    harness.triggerWindowEvent("tauri://destroyed");
    finishPlacement({ x: 900, y: 120 });
    await vi.waitFor(() => expect(onError).toHaveBeenCalledOnce());
    expect(onReady).not.toHaveBeenCalled();
    expect(harness.popup.onMoved).not.toHaveBeenCalled();
  });

  it("closes a popup that reports a sanitized frontend error", async () => {
    const harness = positionedPopupHarness();
    const onError = vi.fn();
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await createIncomingPopup(harness.runtime, onError);

    harness.triggerError();

    await vi.waitFor(() => {
      expect(harness.popup.close).toHaveBeenCalledTimes(1);
      expect(onError).toHaveBeenCalledTimes(1);
    });
  });

  it("does not bypass native validation when placement fails", async () => {
    const harness = positionedPopupHarness();
    const onError = vi.fn();
    const onReady = vi.fn();
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    vi.mocked(harness.runtime.placeCallPopup).mockRejectedValueOnce(new Error("placement failed"));
    await createIncomingPopup(harness.runtime, onError, onReady);

    harness.triggerWindowEvent("tauri://created");
    harness.triggerReady();
    await vi.waitFor(() => {
      expect(harness.popup.close).toHaveBeenCalledTimes(1);
      expect(onError).toHaveBeenCalledTimes(1);
    });
    expect(harness.popup.show).not.toHaveBeenCalled();
    expect(onReady).not.toHaveBeenCalled();
  });
});
