import { getAllWebviews, Webview } from "@tauri-apps/api/webview";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { Window as TauriWindow } from "@tauri-apps/api/window";
import type { CallPopupKind, CallPopupLifecycleStatus } from "../types";
import { windowApi } from "./api";
import { canUseTauriWindowApi } from "./windowPosition";

export const CALL_POPUP_READY_EVENT = "call-popup-ui-ready";
export const CALL_POPUP_ERROR_EVENT = "call-popup-ui-error";
export const INCOMING_CALL_POPUP_LABEL_PREFIX = "incoming-call-";

const INCOMING_POPUP_CLOSE_RETRY_DELAYS_MS = [0, 100, 250, 500, 1_000, 2_000] as const;

export type ClosableCallPopupWindow = Pick<TauriWindow, "label" | "close">;
export type IncomingPopupWindow = ClosableCallPopupWindow & Pick<TauriWindow, "onMoved">;

export interface IncomingCallPopupRuntime {
  getByLabel(label: string): Promise<ClosableCallPopupWindow | null>;
  getAll(): Promise<IncomingPopupWindow[]>;
  delay(timeoutMs: number): Promise<void>;
}

const DEFAULT_INCOMING_CALL_POPUP_RUNTIME: IncomingCallPopupRuntime = {
  // Main can enumerate WebViews. A child view must never make its parent
  // a candidate for incoming window placement or closure.
  async getByLabel(label) {
    const view = await Webview.getByLabel(label);
    return view?.label === label && view.window.label === label ? view.window : null;
  },
  async getAll() {
    return (await getAllWebviews()).filter(view => view.window.label === view.label).map(view => view.window);
  },
  delay: (timeoutMs) => new Promise((resolve) => setTimeout(resolve, timeoutMs)),
};

export type CallPopupErrorReason = Exclude<CallPopupLifecycleStatus, "ready">;

export interface CallPopupReadyPayload {
  label: string;
  kind: CallPopupKind;
}

export interface CallPopupErrorPayload extends CallPopupReadyPayload {
  reason: CallPopupErrorReason;
}

const POPUP_ROUTES: Record<CallPopupKind, string> = {
  incomingCall: "#/incoming-call",
};

export function getIncomingCallIdForPopupLabel(label: string): number | null {
  if (!label.startsWith(INCOMING_CALL_POPUP_LABEL_PREFIX)) {
    return null;
  }

  const rawCallId = label.slice(INCOMING_CALL_POPUP_LABEL_PREFIX.length);
  if (!/^[1-9]\d{0,9}$/.test(rawCallId)) {
    return null;
  }

  const callId = Number(rawCallId);
  return callId <= 0xffff_ffff ? callId : null;
}

export async function getOpenIncomingCallPopups(
  runtime: IncomingCallPopupRuntime = DEFAULT_INCOMING_CALL_POPUP_RUNTIME,
): Promise<Map<number, IncomingPopupWindow>> {
  const popups = new Map<number, IncomingPopupWindow>();
  const windows = await runtime.getAll();

  for (const popup of windows) {
    const callId = getIncomingCallIdForPopupLabel(popup.label);
    if (callId !== null) {
      popups.set(callId, popup);
    }
  }

  return popups;
}

/**
 * Closes an incoming-call WebView even when termination races native creation.
 * A close requested before tauri://created can fail because the label does not
 * exist yet, so bounded retries cover the popup's three-second readiness window.
 */
export async function closeIncomingCallPopupReliably(
  callId: number,
  trackedPopup: ClosableCallPopupWindow | null = null,
  runtime: IncomingCallPopupRuntime = DEFAULT_INCOMING_CALL_POPUP_RUNTIME,
): Promise<boolean> {
  const label = `${INCOMING_CALL_POPUP_LABEL_PREFIX}${callId}`;

  for (const delayMs of INCOMING_POPUP_CLOSE_RETRY_DELAYS_MS) {
    if (delayMs > 0) {
      await runtime.delay(delayMs);
    }

    let resolvedPopup: ClosableCallPopupWindow | null = null;
    try {
      resolvedPopup = await runtime.getByLabel(label);
    } catch {
      // A later lookup can succeed after native WebView creation completes.
    }

    // Each lookup constructs a new JS handle for the same native label.
    const popup = resolvedPopup ?? trackedPopup;
    if (popup?.label !== label) continue;
    try {
      await popup.close();
      if (!(await runtime.getByLabel(label))) return true;
    } catch {
      // Retry when the native window or confirmation was not available.
    }
  }

  try {
    const remaining = await runtime.getByLabel(label);
    return remaining === null;
  } catch {
    return false;
  }
}

export function getCallPopupKindForLabel(label: string): CallPopupKind | null {
  return getIncomingCallIdForPopupLabel(label) === null ? null : "incomingCall";
}

export function isExpectedCallPopupRoute(kind: CallPopupKind, hash: string): boolean {
  const expectedRoute = POPUP_ROUTES[kind];
  return hash === expectedRoute || hash.startsWith(`${expectedRoute}?`);
}

function currentPopupIdentity(): CallPopupReadyPayload | null {
  if (
    typeof window === "undefined" ||
    !canUseTauriWindowApi(window)
  ) {
    return null;
  }

  try {
    const label = getCurrentWebviewWindow().label;
    const kind = getCallPopupKindForLabel(label);
    return kind ? { label, kind } : null;
  } catch {
    // Tauri metadata can be briefly unavailable during the first module tick.
    // Popup diagnostics must never block the main React bootstrap.
    return null;
  }
}

function reportPopupError(
  reason: CallPopupErrorReason,
): void {
  void windowApi.reportCallPopupLifecycle(reason).catch(() => {
    // The hidden-window readiness timeout remains the fallback if event IPC fails.
  });
}

export function notifyCallPopupReady(expectedKind: CallPopupKind): void {
  const identity = currentPopupIdentity();
  if (!identity) {
    return;
  }
  if (
    identity.kind !== expectedKind ||
    !isExpectedCallPopupRoute(expectedKind, window.location.hash)
  ) {
    reportPopupError("invalid_route");
    return;
  }

  void windowApi.reportCallPopupLifecycle("ready").catch(() => {
    // The creator will close and retry a popup that cannot acknowledge readiness.
  });
}

/** React catches render failures before global error forwarding sees them. */
export function notifyCallPopupRuntimeError(): void {
  const identity = currentPopupIdentity();
  if (identity) reportPopupError("runtime_error");
}

export function installCallPopupErrorForwarding(): () => void {
  const identity = currentPopupIdentity();
  if (!identity) {
    return () => undefined;
  }

  const reportedReasons = new Set<CallPopupErrorReason>();
  const reportOnce = (reason: CallPopupErrorReason) => {
    if (reportedReasons.has(reason)) {
      return;
    }
    reportedReasons.add(reason);
    reportPopupError(reason);
  };
  const handleError = () => reportOnce("runtime_error");
  const handleUnhandledRejection = () => reportOnce("unhandled_rejection");

  window.addEventListener("error", handleError);
  window.addEventListener("unhandledrejection", handleUnhandledRejection);

  if (!isExpectedCallPopupRoute(identity.kind, window.location.hash)) {
    reportOnce("invalid_route");
  }

  return () => {
    window.removeEventListener("error", handleError);
    window.removeEventListener("unhandledrejection", handleUnhandledRejection);
  };
}
