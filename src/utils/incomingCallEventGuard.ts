import type { ActiveCall } from "../types";

export function shouldHandleIncomingCallEvent(
  callId: number,
  activeCalls: ActiveCall[],
  popupAlreadyOpen: boolean,
): boolean {
  return (
    !popupAlreadyOpen &&
    !activeCalls.some((activeCall) => activeCall.callId === callId)
  );
}
