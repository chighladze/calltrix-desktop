import type { PendingIncomingAction } from "./incomingCallActions";

const CHANNEL_NAME = "calltrix:incoming-call-actions:v1";
const STORAGE_KEY = "calltrix:incoming-call-action-event:v1";
const LOCAL_EVENT_NAME = "calltrix-incoming-call-action";
const MAX_ACTION_MESSAGE_LENGTH = 240;

export type IncomingCallActionPhase = "pending" | "unconfirmed" | "completed" | "failed";

export interface IncomingCallActionUpdate {
  callId: number;
  action: PendingIncomingAction;
  phase: IncomingCallActionPhase;
  message?: string;
}

export interface IncomingCallActionViewState {
  callId: number;
  action: PendingIncomingAction;
  pending: boolean;
  unconfirmed: boolean;
  error: string | null;
}

const ACTIONS: ReadonlySet<string> = new Set(["answer", "decline", "transfer"]);
const PHASES: ReadonlySet<string> = new Set(["pending", "unconfirmed", "completed", "failed"]);

export function isIncomingCallActionUpdate(value: unknown): value is IncomingCallActionUpdate {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Record<string, unknown>;
  if (
    !Number.isSafeInteger(candidate.callId) ||
    (candidate.callId as number) <= 0 ||
    typeof candidate.action !== "string" ||
    !ACTIONS.has(candidate.action) ||
    typeof candidate.phase !== "string" ||
    !PHASES.has(candidate.phase)
  ) {
    return false;
  }

  if (candidate.message !== undefined) {
    if (
      typeof candidate.message !== "string" ||
      candidate.message.length === 0 ||
      candidate.message.length > MAX_ACTION_MESSAGE_LENGTH
    ) {
      return false;
    }
  }

  return candidate.phase !== "failed" || typeof candidate.message === "string";
}

export function reduceIncomingCallActionUpdate(
  current: IncomingCallActionViewState | null,
  update: IncomingCallActionUpdate,
): IncomingCallActionViewState | null {
  if (update.phase === "pending") {
    return {
      callId: update.callId,
      action: update.action,
      pending: true,
      unconfirmed: false,
      error: null,
    };
  }

  if (
    current &&
    (current.callId !== update.callId || current.action !== update.action)
  ) {
    return current;
  }

  if (update.phase === "unconfirmed") {
    return {
      callId: update.callId,
      action: update.action,
      pending: false,
      unconfirmed: true,
      error: update.message ?? "The call action result is still being confirmed.",
    };
  }

  if (update.phase === "failed") {
    return {
      callId: update.callId,
      action: update.action,
      pending: false,
      unconfirmed: false,
      error: update.message ?? "The incoming call action failed. Please try again.",
    };
  }

  return null;
}

export function getIncomingCallActionStatusMessage(
  state: IncomingCallActionViewState,
): string {
  if (state.error) return state.error;
  if (state.action === "answer") return "Answering incoming call...";
  if (state.action === "decline") return "Declining incoming call...";
  return "Transferring incoming call...";
}

/**
 * BroadcastChannel coordinates the main and incoming-call webviews without a
 * broader Tauri event permission. localStorage is a best-effort fallback for
 * older embedded engines. The Rust call state remains the atomic authority.
 */
export function publishIncomingCallActionUpdate(update: IncomingCallActionUpdate): void {
  if (!isIncomingCallActionUpdate(update)) return;

  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(LOCAL_EVENT_NAME, { detail: update }));
  }

  if (typeof BroadcastChannel !== "undefined") {
    try {
      const channel = new BroadcastChannel(CHANNEL_NAME);
      channel.postMessage(update);
      channel.close();
      return;
    } catch {
      // Fall through to the same-origin storage event bridge.
    }
  }

  try {
    if (typeof localStorage === "undefined") return;
    localStorage.setItem(STORAGE_KEY, JSON.stringify(update));
    localStorage.removeItem(STORAGE_KEY);
  } catch {
    // Cross-window UI synchronization is best effort; Rust still serializes actions.
  }
}

export function subscribeToIncomingCallActionUpdates(
  handler: (update: IncomingCallActionUpdate, via: "local" | "channel") => void,
): () => void {
  let channel: BroadcastChannel | null = null;
  if (typeof BroadcastChannel !== "undefined") {
    try {
      channel = new BroadcastChannel(CHANNEL_NAME);
      channel.addEventListener("message", (event) => {
        if (isIncomingCallActionUpdate(event.data)) handler(event.data, "channel");
      });
    } catch {
      channel = null;
    }
  }

  const handleStorage = (event: StorageEvent) => {
    if (event.key !== STORAGE_KEY || !event.newValue) return;
    try {
      const payload: unknown = JSON.parse(event.newValue);
      if (isIncomingCallActionUpdate(payload)) handler(payload, "channel");
    } catch {
      // Ignore malformed cross-window state.
    }
  };

  const handleLocal = (event: Event) => {
    const payload = (event as CustomEvent<unknown>).detail;
    if (isIncomingCallActionUpdate(payload)) handler(payload, "local");
  };

  if (typeof window !== "undefined") {
    window.addEventListener(LOCAL_EVENT_NAME, handleLocal);
    if (channel === null) {
      window.addEventListener("storage", handleStorage);
    }
  }

  return () => {
    channel?.close();
    if (typeof window !== "undefined") {
      window.removeEventListener(LOCAL_EVENT_NAME, handleLocal);
      window.removeEventListener("storage", handleStorage);
    }
  };
}
