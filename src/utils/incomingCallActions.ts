export type PendingIncomingAction = "answer" | "decline" | "transfer";

export interface IncomingActionGate {
  tryStart: (action: PendingIncomingAction) => boolean;
  finish: (action: PendingIncomingAction) => void;
}

export function createIncomingActionGate(): IncomingActionGate {
  let pending: PendingIncomingAction | null = null;

  return {
    tryStart(action) {
      if (pending !== null) return false;
      pending = action;
      return true;
    },
    finish(action) {
      if (pending === action) {
        pending = null;
      }
    },
  };
}
