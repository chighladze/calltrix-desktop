import type { StartupRecoveryNotice } from "../types";
import type { IncomingCallActionUpdate } from "./incomingCallActionChannel";
import type { RuntimeDiagnosticInput } from "./runtimeErrors";

export type AppNotificationSource = "startup-recovery" | "incoming-action" | "notes-window" | "runtime";
export type AppNotificationTone = "error" | "warning" | "info" | "pending";
export interface AppNotificationItem {
  id: string;
  sequence: number;
  source: AppNotificationSource;
  tone: AppNotificationTone;
  title: string;
  message: string;
  dismissible: boolean;
}
interface IncomingIncident {
  id: string;
  sequence: number;
  phase: IncomingCallActionUpdate["phase"];
}
export interface AppNotificationState {
  nextSequence: number;
  items: AppNotificationItem[];
  dismissed: string[];
  startupKeys: string[];
  incoming: Record<string, IncomingIncident>;
  notes: { token: number; id: string; sequence: number; resolved: boolean } | null;
}
export type AppNotificationAction =
  | { type: "startup-loaded"; notices: readonly StartupRecoveryNotice[] }
  | { type: "incoming"; update: IncomingCallActionUpdate }
  | { type: "notes-start"; token: number }
  | { type: "notes-error"; token: number; message: string }
  | { type: "notes-resolved"; token: number }
  | { type: "runtime-error"; runtime: RuntimeDiagnosticInput["runtime"] }
  | { type: "dismiss"; id: string };

export function createAppNotificationState(): AppNotificationState {
  return { nextSequence: 1, items: [], dismissed: [], startupKeys: [], incoming: {}, notes: null };
}

export const MAX_TRANSIENT_NOTIFICATIONS = 20;
export const MAX_RECENT_INCOMING_INCIDENTS = 128;

function retainNotifications(state: AppNotificationState): AppNotificationState {
  const settled = Object.entries(state.incoming)
    .filter(([, incident]) => incident.phase === "completed" || incident.phase === "failed")
    .sort((left, right) => right[1].sequence - left[1].sequence);
  const retired = settled.slice(MAX_RECENT_INCOMING_INCIDENTS);
  const incoming = { ...state.incoming };
  for (const [key] of retired) {
    delete incoming[key];
  }
  const retainedFailures = new Set(state.items
    .filter(item => item.source !== "startup-recovery" && item.dismissible)
    .sort((left, right) => right.sequence - left.sequence)
    .slice(0, MAX_TRANSIENT_NOTIFICATIONS).map(item => item.id));
  return {
    ...state, incoming,
    // Startup recovery and active pending/unconfirmed work are never evicted.
    items: state.items.filter(item => item.source === "startup-recovery" || !item.dismissible || retainedFailures.has(item.id)),
    // Startup keys and incoming phases already suppress duplicates. Only the
    // current Notes request needs a separate dismissal tombstone.
    dismissed: state.dismissed.filter(id => id === state.notes?.id),
  };
}

function replaceItem(state: AppNotificationState, item: AppNotificationItem): AppNotificationState {
  if (state.dismissed.includes(item.id)) return state;
  return { ...state, items: [...state.items.filter(current => current.id !== item.id), item] };
}

const STARTUP_TITLES: Record<string, string> = {
  settings: "Settings recovery", accounts: "Account recovery", database: "Local data recovery",
  keychain: "Credential storage recovery",
};
const ACTION_NAMES = { answer: "Answer", decline: "Decline", transfer: "Transfer" } as const;
const PENDING_TITLES = {
  answer: "Answering incoming call…", decline: "Declining incoming call…", transfer: "Transferring incoming call…",
} as const;

export function getPendingIncomingAction(
  state: AppNotificationState,
  callId: number,
): IncomingCallActionUpdate | undefined {
  for (const action of ["answer", "decline", "transfer"] as const) {
    const phase = state.incoming[`${callId}:${action}`]?.phase;
    if (phase === "pending" || phase === "unconfirmed") return { callId, action, phase };
  }
}

/** Presentation state only. Dismissing a notice never changes native call guards. */
export function appNotificationReducer(state: AppNotificationState, action: AppNotificationAction): AppNotificationState {
  return retainNotifications(reduceNotification(state, action));
}

function reduceNotification(state: AppNotificationState, action: AppNotificationAction): AppNotificationState {
  if (action.type === "dismiss") {
    if (!state.items.some(item => item.id === action.id && item.dismissible)) return state;
    return { ...state, items: state.items.filter(item => item.id !== action.id), dismissed: [...state.dismissed, action.id] };
  }
  if (action.type === "startup-loaded") {
    let next = state;
    for (const notice of action.notices) {
      // Exact duplicate snapshots describe the same startup incident. This local
      // key is never used in DOM IDs, logs, storage or desktop notifications.
      const key = JSON.stringify([notice.kind, notice.severity, notice.message, notice.action]);
      if (next.startupKeys.includes(key)) continue;
      const sequence = next.nextSequence;
      next = {
        ...next, nextSequence: sequence + 1, startupKeys: [...next.startupKeys, key],
        items: [...next.items, {
          id: `notice-${sequence}`, sequence, source: "startup-recovery", tone: notice.severity,
          title: Object.prototype.hasOwnProperty.call(STARTUP_TITLES, notice.kind) ? STARTUP_TITLES[notice.kind] : "Startup recovery",
          message: `${notice.message} ${notice.action}`.trim(), dismissible: true,
        }],
      };
    }
    // An empty/older response cannot discard a significant recovery notice.
    return next;
  }
  if (action.type === "notes-start") {
    if (state.notes && action.token <= state.notes.token) return state;
    const sequence = state.nextSequence;
    return {
      ...state, nextSequence: sequence + 1,
      items: state.items.filter(item => item.source !== "notes-window"),
      notes: { token: action.token, id: `notice-${sequence}`, sequence, resolved: false },
    };
  }
  if (action.type === "notes-error" || action.type === "notes-resolved") {
    if (!state.notes || state.notes.token !== action.token || state.notes.resolved) return state;
    if (action.type === "notes-resolved") {
      return { ...state, items: state.items.filter(item => item.id !== state.notes?.id), notes: { ...state.notes, resolved: true } };
    }
    return replaceItem(state, {
      id: state.notes.id, sequence: state.notes.sequence, source: "notes-window", tone: "error",
      title: "Notes window unavailable", message: action.message, dismissible: true,
    });
  }

  if (action.type === "runtime-error") {
    const sequence = state.nextSequence;
    return {
      ...state, nextSequence: sequence + 1,
      items: [...state.items, {
        id: `notice-${sequence}`, sequence, source: "runtime", tone: "error",
        title: "Application problem",
        message: `An unexpected error occurred. If a control stops responding, reload this window. Local code: ${action.runtime.phase}/${action.runtime.errorKind}.`,
        dismissible: true,
      }],
    };
  }

  const update = action.update;
  const key = `${update.callId}:${update.action}`;
  const previous = state.incoming[key];
  // The bounded cache suppresses recent duplicates. Unknown identities remain
  // eligible: a lower call ID may still be live after newer calls have ended.
  // Completion is terminal for a call/action identity. Ignore delayed duplicate
  // broadcasts, including stale pending events after the call has ended.
  if (previous?.phase === "completed") return state;
  if (previous?.phase === update.phase) return state;
  if (previous?.phase === "failed" && update.phase === "unconfirmed") return state;
  if (previous?.phase === "unconfirmed" && update.phase === "pending") return state;
  const isRetry = previous?.phase === "failed" && update.phase === "pending";
  const sequence = previous && !isRetry ? previous.sequence : state.nextSequence;
  const id = previous && !isRetry ? previous.id : `notice-${sequence}`;
  let next: AppNotificationState = {
    ...state,
    nextSequence: previous && !isRetry ? state.nextSequence : sequence + 1,
    incoming: { ...state.incoming, [key]: { id, sequence, phase: update.phase } },
    items: isRetry ? state.items.filter(item => item.id !== previous.id) : state.items,
  };
  if (update.phase === "completed") return { ...next, items: next.items.filter(item => item.id !== id) };
  const pending = update.phase === "pending";
  const unconfirmed = update.phase === "unconfirmed";
  next = replaceItem(next, {
    id, sequence, source: "incoming-action",
    tone: pending ? "pending" : unconfirmed ? "warning" : "error",
    title: pending ? PENDING_TITLES[update.action] : unconfirmed
      ? `${ACTION_NAMES[update.action]} is still being confirmed`
      : `Could not ${update.action} incoming call`,
    message: pending ? "Waiting for the call to respond." : unconfirmed
      ? "The call state will refresh automatically. Confirmation is still pending."
      : update.message ?? "The incoming call action failed. Please try again.",
    dismissible: !pending && !unconfirmed,
  });
  return next;
}

export function sortAppNotifications(items: readonly AppNotificationItem[]): AppNotificationItem[] {
  const priorities: Record<AppNotificationTone, number> = { error: 3, warning: 2, pending: 1, info: 0 };
  const priority = (item: AppNotificationItem) => (item.source === "incoming-action" ? 10 : 0) + priorities[item.tone];
  return [...items].sort((left, right) => priority(right) - priority(left) || right.sequence - left.sequence);
}
