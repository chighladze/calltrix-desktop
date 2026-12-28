import { PhoneOff, X } from "lucide-react";
import { useState } from "react";
import { useIncomingCallActionUpdates } from "../hooks/useIncomingCallActionUpdates";
import { useCallStore } from "../store/callStore";
import { cancelOutgoingCall, hangupCall } from "../utils/outgoingCall";
import { CallEncryptionLabel } from "./AlphaNetworkNotice";

interface Props {
  showActiveCall: boolean;
  onReturnToCall: () => void;
}

// The SIP state can arrive before the answering window's action update.
// Keep a single progress indicator until SIP confirms the outcome.
export function IncomingAnswerStatus({ callId }: { callId: number }) {
  const localUnconfirmed = useCallStore(state => state.answerUnconfirmedCallIds.includes(callId));
  const [remoteUnconfirmed, setRemoteUnconfirmed] = useState(false);
  useIncomingCallActionUpdates(update => {
    if (update.callId !== callId || update.action !== "answer") return;
    if (update.phase !== "pending") setRemoteUnconfirmed(update.phase === "unconfirmed");
  });
  const unconfirmed = localUnconfirmed || remoteUnconfirmed;
  return (
    <p role="status" aria-busy={!unconfirmed} className={unconfirmed ? "text-xs text-warning-300" : "text-xs text-surface-200"}>
      {unconfirmed ? "Answer result unconfirmed. Waiting for the current call state." : "Answering incoming call…"}
    </p>
  );
}

// Lives in the app layout: changing pages never loses setup, cancellation,
// errors, or the ability to end a call.
export function OutgoingCallStatus({ showActiveCall, onReturnToCall }: Props) {
  const attempt = useCallStore((state) => state.outgoingAttempt);
  const error = useCallStore((state) => state.callActionError);
  const clearError = useCallStore((state) => state.setCallActionError);
  const calls = useCallStore((state) => state.activeCalls);
  const hangupPending = useCallStore((state) => state.hangupPendingCallIds);
  const hangupUnconfirmed = useCallStore((state) => state.hangupUnconfirmedCallIds);
  const activeCall = showActiveCall
    ? calls.find(
        (call) =>
          call.state !== "disconnected" &&
          !(call.direction === "incoming" && call.state === "ringing")
      )
    : undefined;
  if (!attempt && !error && !activeCall) return null;
  const busy = activeCall ? hangupPending.includes(activeCall.callId) : false;
  const unconfirmed = activeCall ? hangupUnconfirmed.includes(activeCall.callId) : false;
  return (
    <div className="mx-2 mt-1 shrink-0 space-y-1 text-xs">
      {attempt && (
        <div className="flex items-center gap-2 rounded-lg border border-primary-500/30 bg-primary-500/10 px-2.5 py-2">
          <span
            role="status"
            aria-live="polite"
            aria-busy={attempt.phase === "starting"}
            className="min-w-0 flex-1 break-words"
          >
            {attempt.phase === "starting"
              ? "Starting call..."
              : attempt.phase === "cancelling"
                ? "Cancellation requested. Waiting for the call service..."
                : "Call setup is unconfirmed. Waiting to cancel; new calls are paused."}
          </span>
          <button
            type="button"
            onClick={cancelOutgoingCall}
            disabled={
              attempt.phase !== "starting" &&
              !(attempt.phase === "timedOut" && attempt.resolvedCallId !== undefined)
            }
            aria-label="Cancel outgoing call"
            className="shrink-0 rounded-lg border border-danger-500/40 px-2 py-2 text-danger-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-danger-300 disabled:opacity-50"
          >
            {attempt.resolvedCallId !== undefined ? "Retry cancellation" : "Cancel"}
          </button>
        </div>
      )}
      {activeCall?.direction === "incoming" && activeCall.state === "connecting" ? (
        <IncomingAnswerStatus key={activeCall.callId} callId={activeCall.callId} />
      ) : activeCall && (
        <div className="flex items-center gap-2 rounded-lg border border-white/10 bg-white/5 px-2.5 py-2">
          <button
            type="button"
            onClick={onReturnToCall}
            className="min-w-0 flex-1 truncate rounded text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300"
            aria-label="Return to call"
          >
            {unconfirmed
              ? "Hang up result unconfirmed. Waiting for call state."
              : busy
                ? "Ending call..."
                : "Return to call"}
          </button>
          <CallEncryptionLabel call={activeCall} />
          <button
            type="button"
            onClick={() => void hangupCall(activeCall.callId)}
            disabled={busy || unconfirmed}
            aria-busy={busy}
            aria-label={unconfirmed ? "Hang up result unconfirmed; waiting for call state" : "Hang up"}
            title={unconfirmed ? "Hang up result unconfirmed; waiting for call state" : busy ? "Ending call..." : "Hang up"}
            className="shrink-0 rounded-lg border border-danger-500/40 p-2 text-danger-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-danger-300 disabled:opacity-50"
          >
            <PhoneOff aria-hidden="true" size={16} />
          </button>
        </div>
      )}
      {error && (
        <div
          role="alert"
          className="flex items-start gap-2 rounded-lg border border-danger-500/30 bg-danger-500/10 px-2.5 py-2 text-danger-200"
        >
          <span className="min-w-0 flex-1 break-words">{error}</span>
          <button
            type="button"
            onClick={() => clearError(null)}
            aria-label="Dismiss call error"
            className="shrink-0 rounded p-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-danger-300"
          >
            <X aria-hidden="true" size={14} />
          </button>
        </div>
      )}
    </div>
  );
}
