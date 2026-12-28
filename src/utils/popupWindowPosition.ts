import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import type {
  CallPopupKind,
  CallPopupPlacement,
  CallPopupPlacementRequest,
  PhysicalWindowPosition,
} from "../types";
import { windowApi } from "./api";
import {
  CALL_POPUP_ERROR_EVENT,
  CALL_POPUP_READY_EVENT,
  type CallPopupErrorPayload,
  type CallPopupReadyPayload,
} from "./callPopupLifecycle";

export interface PopupPositionKeys {
  x: string;
  y: string;
}

interface PopupPositionStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

type PopupWindowOptions = NonNullable<ConstructorParameters<typeof WebviewWindow>[1]>;

interface PositionedPopupOptions {
  label: string;
  windowOptions: PopupWindowOptions;
  positionKeys: PopupPositionKeys;
  kind: CallPopupKind;
  randomize?: boolean;
  bringMainToFront?: boolean;
  description: string;
  shouldPresent?: (alreadyPlaced: boolean) => boolean;
  onError?: () => void;
  onReady?: () => void;
  onInline: () => void;
  readinessTimeoutMs?: number;
}

export interface PositionedPopupRuntime {
  createWindow(label: string, options: PopupWindowOptions): WebviewWindow;
  placeCallPopup(request: CallPopupPlacementRequest): Promise<CallPopupPlacement>;
  listenForReady(handler: (payload: CallPopupReadyPayload) => void): Promise<UnlistenFn>;
  listenForError(handler: (payload: CallPopupErrorPayload) => void): Promise<UnlistenFn>;
  setTimer(handler: () => void, timeoutMs: number): ReturnType<typeof setTimeout>;
  clearTimer(timer: ReturnType<typeof setTimeout>): void;
}

const DEFAULT_POSITIONED_POPUP_RUNTIME: PositionedPopupRuntime = {
  createWindow: (label, options) => new WebviewWindow(label, options),
  placeCallPopup: (request) => windowApi.placeCallPopup(request),
  listenForReady: (handler) =>
    listen<CallPopupReadyPayload>(CALL_POPUP_READY_EVENT, ({ payload }) => handler(payload)),
  listenForError: (handler) =>
    listen<CallPopupErrorPayload>(CALL_POPUP_ERROR_EVENT, ({ payload }) => handler(payload)),
  setTimer: (handler, timeoutMs) => setTimeout(handler, timeoutMs),
  clearTimer: (timer) => clearTimeout(timer),
};

const DEFAULT_POPUP_READINESS_TIMEOUT_MS = 3_000;
const INITIAL_PLACEMENT_RETRY_MS = 250;

export const INCOMING_CALL_POPUP_POSITION_KEYS: PopupPositionKeys = {
  x: "incomingCallX",
  y: "incomingCallY",
};

function getLocalStorage(): PopupPositionStorage | null {
  if (typeof window === "undefined") {
    return null;
  }

  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

function parseSavedCoordinate(raw: string | null): number | null {
  const normalized = raw?.trim() ?? "";
  if (!/^-?\d+$/.test(normalized)) {
    return null;
  }

  const parsed = Number(normalized);
  if (!Number.isSafeInteger(parsed) || parsed < -2_147_483_648 || parsed > 2_147_483_647) {
    return null;
  }
  return parsed;
}

export function readStoredPopupPosition(
  keys: PopupPositionKeys,
  storage: PopupPositionStorage | null = getLocalStorage(),
): PhysicalWindowPosition | null {
  if (!storage) {
    return null;
  }

  try {
    const x = parseSavedCoordinate(storage.getItem(keys.x));
    const y = parseSavedCoordinate(storage.getItem(keys.y));
    return x === null || y === null ? null : { x, y };
  } catch {
    return null;
  }
}

// Programmatic reflow must not replace the operator's saved drag position.
interface TrackedMoves {
  repositioning: boolean;
  programmaticPosition: PhysicalWindowPosition | null;
  unlisten?: UnlistenFn;
}
const trackedMoves = new WeakMap<Pick<WebviewWindow, "onMoved">, TrackedMoves>();

async function detachPopupListener(unlisten?: UnlistenFn | null) {
  try {
    await unlisten?.();
  } catch {
    // The native window can disappear before the listener is released.
  }
}

export function stopTrackingPopupMoves(popup: Pick<WebviewWindow, "onMoved">) {
  const moves = trackedMoves.get(popup);
  trackedMoves.delete(popup);
  void detachPopupListener(moves?.unlisten);
}

export async function recheckIncomingPopupPosition(
  popup: Pick<WebviewWindow, "label" | "onMoved">,
): Promise<CallPopupPlacement> {
  const moves = trackedMoves.get(popup);
  if (moves) moves.repositioning = true;
  try {
    const position = await windowApi.placeCallPopup({
      label: popup.label, kind: "incomingCall", savedPosition: null,
      randomize: false, focus: false, bringMainToFront: false,
    });
    if (moves) moves.programmaticPosition = position;
    return position;
  } finally {
    if (moves) moves.repositioning = false;
  }
}

export function persistPopupPositionOnMove(
  popup: Pick<WebviewWindow, "onMoved">,
  keys: PopupPositionKeys,
  label: string,
  initialPosition: PhysicalWindowPosition | null = null,
  storage: PopupPositionStorage | null = getLocalStorage(),
) {
  stopTrackingPopupMoves(popup);
  const moves: TrackedMoves = { repositioning: false, programmaticPosition: initialPosition };
  trackedMoves.set(popup, moves);

  popup.onMoved(({ payload }) => {
    if (trackedMoves.get(popup) !== moves || moves.repositioning) return;
    const { x, y } = payload ?? {};
    if (typeof x !== "number" || typeof y !== "number") {
      return;
    }
    if (!Number.isFinite(x) || !Number.isFinite(y)) {
      return;
    }

    const rounded = { x: Math.round(x), y: Math.round(y) };
    if (
      moves.programmaticPosition &&
      Math.abs(rounded.x - moves.programmaticPosition.x) <= 2 &&
      Math.abs(rounded.y - moves.programmaticPosition.y) <= 2
    ) {
      return;
    }
    moves.programmaticPosition = null;

    if (!storage) {
      return;
    }
    try {
      storage.setItem(keys.x, rounded.x.toString());
      storage.setItem(keys.y, rounded.y.toString());
    } catch {
      // Position persistence is best-effort; the popup remains usable.
    }
  }).then(unlisten => {
    if (trackedMoves.get(popup) === moves) moves.unlisten = unlisten;
    else void detachPopupListener(unlisten);
  }).catch(() => {
    console.error(`Failed to attach ${label} position listener`);
  });
}

export async function createPositionedPopup({
  label,
  windowOptions,
  positionKeys,
  kind,
  randomize = false,
  bringMainToFront = false,
  description,
  onError,
  onReady,
  onInline,
  shouldPresent = () => true,
  readinessTimeoutMs = DEFAULT_POPUP_READINESS_TIMEOUT_MS,
}: PositionedPopupOptions, runtime = DEFAULT_POSITIONED_POPUP_RUNTIME): Promise<WebviewWindow> {
  let popup: WebviewWindow | null = null;
  let nativeCreated = false;
  let uiReady = false;
  let revealStarted = false;
  let presentationComplete = false;
  let failed = false;
  let readinessTimer: ReturnType<typeof setTimeout> | null = null;
  let unlistenReady: UnlistenFn | null = null;
  let unlistenError: UnlistenFn | null = null;

  const cleanupReadiness = () => {
    if (readinessTimer !== null) {
      runtime.clearTimer(readinessTimer);
      readinessTimer = null;
    }
    void detachPopupListener(unlistenReady);
    unlistenReady = null;
    void detachPopupListener(unlistenError);
    unlistenError = null;
  };

  const fail = (reason: string, nativeFailure?: "destroyed" | "rejected") => {
    if (failed || (revealStarted && nativeFailure !== "destroyed")) {
      return;
    }
    failed = true;
    cleanupReadiness();
    console.error(`Failed to prepare ${description}: ${reason}`);
    // A rejected or destroyed window no longer owns its label. Closing by
    // label could dismiss the original window or a replacement.
    if (popup && !nativeFailure) {
      void popup.close().catch(() => undefined).finally(() => onError?.());
    } else {
      onError?.();
    }
  };

  const place = async (retry: boolean) => {
    if (!popup || failed) return;
    try {
      const activate = !retry && bringMainToFront;
      const initialPosition = retry && !shouldPresent(false) ? null : await runtime.placeCallPopup({
        label,
        kind,
        savedPosition: readStoredPopupPosition(positionKeys),
        randomize,
        focus: kind === "incomingCall" && activate,
        bringMainToFront: activate,
      });
      if (failed) return;
      if (!shouldPresent(true)) {
        presentationComplete = true;
        await popup.close().catch(() => undefined);
        return;
      }
      if (initialPosition === null) {
        if (!retry) {
          // A monitor or main window may still be settling. Keep this ready
          // WebView hidden until native placement has checked the layout again.
          readinessTimer = runtime.setTimer(() => {
            readinessTimer = null;
            void place(true);
          }, INITIAL_PLACEMENT_RETRY_MS);
          return;
        }
        // Closing this hidden WebView is the expected inline handoff.
        presentationComplete = true;
        onInline();
        await popup.close().catch(() => undefined);
        return;
      }
      persistPopupPositionOnMove(
        popup,
        positionKeys,
        description,
        initialPosition,
      );
      onReady?.();
      presentationComplete = true;
    } catch {
      if (failed) return;
      // Placement failure may mean the call has ended or authorization changed.
      // Do not bypass native validation with a direct show fallback.
      failed = true;
      await popup.close().catch(() => undefined);
      onError?.();
    }
  };

  const reveal = () => {
    if (!popup || failed || revealStarted || !nativeCreated || !uiReady) return;
    if (!shouldPresent(false)) { fail("call no longer awaiting answer"); return; }
    revealStarted = true;
    cleanupReadiness();
    void place(false);
  };

  try {
    unlistenReady = await runtime.listenForReady((payload) => {
      if (payload.label !== label || payload.kind !== kind) {
        return;
      }
      uiReady = true;
      void reveal();
    });
    unlistenError = await runtime.listenForError((payload) => {
      if (payload.label !== label || payload.kind !== kind) {
        return;
      }
      fail(payload.reason);
    });
  } catch {
    cleanupReadiness();
    onError?.();
    throw new Error(`Unable to monitor ${description} readiness`);
  }

  try {
    popup = runtime.createWindow(label, {
      ...windowOptions,
      center: false,
      focus: false,
      visible: false,
    });
  } catch {
    cleanupReadiness();
    onError?.();
    throw new Error(`Unable to create ${description}`);
  }
  readinessTimer = runtime.setTimer(
    () => fail("UI readiness timeout"),
    readinessTimeoutMs,
  );

  popup.once("tauri://created", () => {
    nativeCreated = true;
    void reveal();
  }).catch(() => {
    fail("creation listener unavailable");
  });

  popup.once("tauri://error", () => {
    fail("native WebView creation failed", "rejected");
  }).catch(() => {
    fail("error listener unavailable");
  });

  popup.once("tauri://destroyed", () => {
    if (!presentationComplete) fail("native WebView destroyed before readiness", "destroyed");
    else cleanupReadiness();
  }).catch(() => undefined);

  return popup;
}
