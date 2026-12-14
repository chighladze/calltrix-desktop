import type { ActiveCall, IncomingCallStatus } from "../types";
import { useCallStore } from "../store/callStore";
import { callApi } from "./api";
import { getCallSpeakerMute, getPendingCallMute, getPreCallMute, getPreCallSpeakerMute } from "./callMutePreference";
import { publishIncomingCallActionUpdate, subscribeToIncomingCallActionUpdates } from "./incomingCallActionChannel";

export type PrimaryCallAction =
  | { kind: "answer"; callId: number }
  | { kind: "hangup"; callId: number }
  | { kind: "call" };

type AnswerResult = "answered" | "handledElsewhere";

interface InFlightAnswer {
  visible: Promise<AnswerResult>;
  following: boolean;
  settledElsewhere: () => void;
  unsubscribe: () => void;
}

class AnswerPendingTimeoutError extends Error {}

const inFlightAnswers = new Map<number, InFlightAnswer>();
export const INCOMING_ANSWER_PENDING_TIMEOUT_MS = 15_000;

export function hasLocalAnswerInFlight(callId: number): boolean {
  return inFlightAnswers.has(callId);
}

function answerWithinTimeout(request: Promise<AnswerResult>): Promise<AnswerResult> {
  return new Promise((resolve, reject) => {
    let settled = false;
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      reject(new AnswerPendingTimeoutError("Incoming call answer did not respond in time"));
    }, INCOMING_ANSWER_PENDING_TIMEOUT_MS);
    request.then(
      (result) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve(result);
      },
      (error) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        reject(error);
      },
    );
  });
}

export function shouldKeepIncomingAnswerError(
  errorCallId: number,
  ringingCallId: number | undefined,
): boolean {
  return ringingCallId !== undefined && errorCallId === ringingCallId;
}

export function resolvePrimaryCallAction(calls: ActiveCall[]): PrimaryCallAction {
  const ringingIncomingCall = calls.find(
    (call) => call.direction === "incoming" && call.state === "ringing",
  );
  if (ringingIncomingCall) {
    return { kind: "answer", callId: ringingIncomingCall.callId };
  }

  const activeCall = calls.find(
    (call) => call.state !== "idle" && call.state !== "disconnected",
  );
  if (activeCall) {
    return { kind: "hangup", callId: activeCall.callId };
  }

  return { kind: "call" };
}

export function getIncomingAnswerError(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error ?? "");
  const normalized = message.toLowerCase();

  if (normalized.includes("did not respond in time")) {
    return "Answer is still being confirmed. The current call state will refresh automatically.";
  }
  if (
    normalized.includes("answer is already in progress") ||
    normalized.includes("already being answered")
  ) {
    return "This incoming call is already being answered. Please wait.";
  }
  if (
    normalized.includes("not ringing") ||
    normalized.includes("not found") ||
    normalized.includes("no longer")
  ) {
    return "This incoming call is no longer available.";
  }
  if (
    normalized.includes("rtp") ||
    normalized.includes("audio") ||
    normalized.includes("device") ||
    normalized.includes("input stream") ||
    normalized.includes("output stream")
  ) {
    return "Could not open the call audio devices. Check the headset and microphone, then try again.";
  }
  if (
    normalized.includes("already preparing") ||
    normalized.includes("single-call") ||
    normalized.includes("another active call")
  ) {
    return "Another call is already being connected. Please wait and try again.";
  }
  if (
    normalized.includes("socket") ||
    normalized.includes("network") ||
    normalized.includes("send 200")
  ) {
    return "Could not reach the SIP server to answer this call. Please try again.";
  }

  return "Could not answer the incoming call. Please try again.";
}

/**
 * Shares one Answer request per call inside a webview and publishes bounded,
 * privacy-safe progress to sibling webviews. The SIP runtime remains the
 * cross-window atomic authority if two windows act before delivery.
 */
export function answerIncomingCall(callId: number, source?: "hotkey"): Promise<AnswerResult> {
  const existing = inFlightAnswers.get(callId);
  if (existing) {
    return existing.visible;
  }

  let settledElsewhere!: () => void;
  const otherResult = new Promise<AnswerResult>(resolve => { settledElsewhere = () => resolve("handledElsewhere"); });
  const guard: InFlightAnswer = {
    visible: otherResult, settledElsewhere, following: false, unsubscribe: () => {},
  };
  let peerFailed = false;
  if (typeof window !== "undefined") {
    guard.unsubscribe = subscribeToIncomingCallActionUpdates(update => {
      if (update.callId !== callId || update.action !== "answer") return;
      if (update.phase === "pending") peerFailed = false;
      if (update.phase === "failed") peerFailed = true;
      if (update.phase === "completed" || (update.phase === "failed" && guard.following)) {
        releaseAnswerGuard(callId, guard);
        guard.settledElsewhere();
      }
    });
  }
  // The popup can answer before the main window has processed the incoming
  // event. Give the audio workers their initial mute state in the same request.
  const command = Promise.resolve().then(() => callApi.answer(callId, false, source, {
    microphoneMuted: getPendingCallMute(callId) || getPreCallMute(),
    speakerMuted: getCallSpeakerMute(callId) || getPreCallSpeakerMute(),
  })).then<AnswerResult, AnswerResult>(
    () => {
      if (!releaseAnswerGuard(callId, guard)) return "handledElsewhere";
      publishIncomingCallActionUpdate({ callId, action: "answer", phase: "completed" });
      return "answered";
    },
    (error: unknown) => {
      if (inFlightAnswers.get(callId) !== guard) return "handledElsewhere";
      const message = error instanceof Error ? error.message : error;
      if (message === `Call ${callId} answer is already in progress`) {
        if (peerFailed) {
          releaseAnswerGuard(callId, guard);
        } else {
          // Another actor owns the SIP answer. Its outcome or a fresh snapshot
          // will release the guard. A duplicate must not broadcast a failure.
          guard.following = true;
          useCallStore.getState().setAnswerPending(callId, false);
          useCallStore.getState().setAnswerUnconfirmed(callId, true);
        }
        return "handledElsewhere";
      }
      releaseAnswerGuard(callId, guard);
      publishIncomingCallActionUpdate({ callId, action: "answer", phase: "failed", message: getIncomingAnswerError(error) });
      throw error;
    },
  );
  guard.visible = answerWithinTimeout(Promise.race([command, otherResult])).catch((error: unknown) => {
    if (
      error instanceof AnswerPendingTimeoutError &&
      inFlightAnswers.get(callId) === guard
    ) {
      const current = useCallStore.getState();
      current.setAnswerPending(callId, false);
      current.setAnswerUnconfirmed(callId, true);
      publishIncomingCallActionUpdate({
        callId,
        action: "answer",
        phase: "unconfirmed",
        message:
          "Answer is still being confirmed. The current call state will refresh automatically.",
      });
    }
    throw error;
  });
  inFlightAnswers.set(callId, guard);
  useCallStore.getState().setAnswerPending(callId, true);
  useCallStore.getState().setAnswerUnconfirmed(callId, false);
  publishIncomingCallActionUpdate({ callId, action: "answer", phase: "pending" });
  return guard.visible;
}

function releaseAnswerGuard(callId: number, guard: InFlightAnswer) {
  if (inFlightAnswers.get(callId) !== guard) return false;
  inFlightAnswers.delete(callId);
  guard.unsubscribe();
  const current = useCallStore.getState();
  current.setAnswerPending(callId, false);
  current.setAnswerUnconfirmed(callId, false);
  return true;
}

const ESTABLISHED_ANSWER_STATES = new Set<IncomingCallStatus["state"]>([
  "connected",
  "onHold",
  "transferring",
]);

/** Releases Answer guards only when an authoritative call state proves the outcome. */
export function reconcileIncomingAnswerGuards(calls: ActiveCall[]): void {
  const callById = new Map(
    calls
      .filter((call) => call.state !== "disconnected")
      .map((call) => [call.callId, call]),
  );
  for (const callId of inFlightAnswers.keys()) {
    const call = callById.get(callId);
    reconcileIncomingAnswerGuardStatus(
      callId,
      call
        ? { callId: call.callId, state: call.state, direction: call.direction }
        : null,
    );
  }
}

/** Reconciles one popup-owned Answer guard from the exact-call status IPC. */
export function reconcileIncomingAnswerGuardStatus(
  callId: number,
  status: IncomingCallStatus | null,
): boolean {
  const guard = inFlightAnswers.get(callId);
  if (guard?.following && status?.callId === callId && status.direction === "incoming" && status.state === "ringing") {
    // The loser already observed Connecting in Rust. A subsequent scoped
    // snapshot returning Ringing means the winning setup rolled back.
    releaseAnswerGuard(callId, guard);
    guard.settledElsewhere();
    publishIncomingCallActionUpdate({ callId, action: "answer", phase: "failed", message: "This call is ringing again. You can retry the answer." });
    return false;
  }
  const outcomeProven =
    status === null ||
    (status.callId === callId &&
      (status.direction !== "incoming" || status.state === "disconnected" ||
        ESTABLISHED_ANSWER_STATES.has(status.state)));
  if (!outcomeProven) return false;

  if (!guard) return true;
  releaseAnswerGuard(callId, guard);
  guard.settledElsewhere();
  publishIncomingCallActionUpdate({
    callId,
    action: "answer",
    phase: "completed",
  });
  return true;
}
