import { useAccountStore } from "../store/accountStore";
import { useCallStore, type OutgoingCallAttempt } from "../store/callStore";
import type { ActiveCall, HangupTrigger, IncomingCallStatus } from "../types";
import { callApi } from "./api";
import { getFriendlyCallError } from "./callErrorPresentation";
import { getDialingPrefixValidationError } from "./dialingPrefix";
import { MAX_DIAL_TARGET_CHARACTERS } from "./dialTarget";
import {
  getUnsupportedAccountCapabilityReasons,
  WINDOWS_ALPHA_CAPABILITIES,
} from "./productCapabilities";
import {
  clearPendingCallMute,
  getCallSpeakerMute,
  getPreCallMute,
  getPreCallSpeakerMute,
  setCallSpeakerMute,
  setPendingCallMute,
  setPreCallMute,
  setPreCallSpeakerMute,
} from "./callMutePreference";

// A UI watchdog, not a SIP transaction timer or proof of server cancellation.
export const OUTGOING_SETUP_TIMEOUT_MS = 15_000;
export const CALL_ACTION_PENDING_TIMEOUT_MS = 15_000;
const HANGUP_UNCONFIRMED_ERROR =
  "Hang up is still being confirmed. The current call state will refresh automatically.";
const MEDIA_UNCONFIRMED_ERROR =
  "The call audio control is still being confirmed. The current call state will refresh automatically.";
let requestSequence = 0;
interface HangupGuard {
  decline: boolean;
  request: Promise<void>;
  timedOut: boolean;
  settled: boolean;
  outcome: "pending" | "resolved" | "rejected";
  settlement: Promise<"resolved" | "rejected">;
}

type MediaControl = "mute" | "speaker" | "hold";

interface MediaControlGuard {
  callId: number;
  kind: MediaControl;
  target: boolean;
  request: Promise<void>;
  timedOut: boolean;
  settled: boolean;
  outcome: "pending" | "resolved" | "rejected";
}

const inFlightHangups = new Map<number, HangupGuard>();
const inFlightMediaControls = new Map<string, MediaControlGuard>();

type BoundedResult<T> =
  | { status: "resolved"; value: T }
  | { status: "rejected" }
  | { status: "timedOut" };

function settleWithin<T>(promise: Promise<T>, timeoutMs: number): Promise<BoundedResult<T>> {
  return new Promise((resolve) => {
    let settled = false;
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      resolve({ status: "timedOut" });
    }, timeoutMs);
    promise.then(
      (value) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve({ status: "resolved", value });
      },
      () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve({ status: "rejected" });
      },
    );
  });
}

function clearSettledUnconfirmedError(kind: "hangup" | "media") {
  const current = useCallStore.getState();
  const hasUnconfirmedGuard =
    kind === "hangup"
      ? [...inFlightHangups.values()].some((guard) => guard.timedOut)
      : [...inFlightMediaControls.values()].some((guard) => guard.timedOut);
  const matchingError =
    kind === "hangup" ? HANGUP_UNCONFIRMED_ERROR : MEDIA_UNCONFIRMED_ERROR;
  if (!hasUnconfirmedGuard && current.callActionError === matchingError) {
    current.setCallActionError(null);
  }
}

export interface StartOutgoingCallOptions {
  number: string;
  accountId?: string | null;
  remoteName?: string;
  enableVideo?: boolean;
}

export type StartOutgoingCallResult = { ok: true } | { ok: false; error: string };
export type HangupCallResult =
  | { status: "ignored" | "resolved" | "rejected" | "confirmed" }
  | {
      status: "timedOut";
      settlement: Promise<"resolved" | "rejected">;
    };

function normalizeNumber(value: string): string {
  // Match the existing Rust boundary; punctuation is formatting, not a prefix.
  const number = value.trim().replace(/[\t\n\v\f\r ()-]/g, "");
  if (!number) throw new Error("Dial target is required");
  if (number.length > MAX_DIAL_TARGET_CHARACTERS) throw new Error("Dial target is too long");
  if (!/^(?:\+[0-9]+|[0-9*#]+)$/.test(number))
    throw new Error("Dial target contains unsupported characters");
  return number;
}

function validatePrefixedNumber(number: string, prefix: string) {
  const prefixError = getDialingPrefixValidationError(prefix);
  if (prefixError) return prefixError;
  // The backend alone applies the prefix. Validate the resulting bounds here
  // without changing the number passed over IPC or applying a prefix twice.
  const normalizedPrefix = prefix.trim();
  const pstn = number.startsWith("+") ? number.slice(1) : number;
  if (!normalizedPrefix || pstn.length <= 3 || !/^[0-9]+$/.test(pstn)) return null;
  const prefixMatch = normalizedPrefix.startsWith("+")
    ? normalizedPrefix.slice(1)
    : normalizedPrefix;
  const target = pstn.startsWith(prefixMatch)
    ? (normalizedPrefix.startsWith("+") ? "+" : "") + pstn
    : normalizedPrefix + pstn;
  try {
    normalizeNumber(target);
    return null;
  } catch (error) {
    return getFriendlyCallError(error);
  }
}

export function startOutgoingCall(options: StartOutgoingCallOptions): StartOutgoingCallResult {
  const calls = useCallStore.getState();
  if (calls.outgoingAttempt || calls.activeCalls.some((call) => call.state !== "disconnected")) {
    return { ok: false, error: "Finish the current call or wait for call setup to complete." };
  }
  let number: string;
  try {
    number = normalizeNumber(options.number);
  } catch (error) {
    return { ok: false, error: getFriendlyCallError(error) };
  }
  const accounts = useAccountStore.getState();
  if (accounts.switchingAccountIds.length > 0) {
    return { ok: false, error: "Wait for the SIP account switch to finish before calling." };
  }
  const accountId = options.accountId ?? accounts.selectedAccountId;
  const account = accounts.accounts.find((candidate) => candidate.id === accountId);
  if (!account) return { ok: false, error: "Select a SIP account in Settings before calling." };
  if (!account.enabled)
    return { ok: false, error: "Enable this SIP account in Settings before calling." };
  if (getUnsupportedAccountCapabilityReasons(account).length > 0) {
    return {
      ok: false,
      error:
        "This account is not compatible with the Windows alpha. Choose Use Windows alpha defaults in account settings.",
    };
  }
  const prefixError = validatePrefixedNumber(number, account.dialingPrefix);
  if (prefixError) return { ok: false, error: prefixError };
  if (accounts.getStatus(account.id) !== "registered") {
    return {
      ok: false,
      error: "This SIP account is offline. Select it and go online before calling.",
    };
  }
  if (options.enableVideo && !WINDOWS_ALPHA_CAPABILITIES.videoCalls) {
    return { ok: false, error: "Video calls are not available in this release." };
  }
  const attempt: OutgoingCallAttempt = {
    requestId: String(++requestSequence),
    number,
    remoteName: options.remoteName ?? "",
    accountId: account.id,
    enableVideo: options.enableVideo ?? false,
    startedAt: new Date().toISOString(),
    muted: getPreCallMute(),
    speakerMuted: getPreCallSpeakerMute(),
    phase: "starting",
    events: {},
  };
  if (!calls.beginOutgoingCall(attempt)) {
    return { ok: false, error: "Another call is already starting." };
  }
  void completeOutgoingCall(attempt);
  return { ok: true };
}

async function completeOutgoingCall(attempt: OutgoingCallAttempt) {
  const watchdog = setTimeout(() => {
    const store = useCallStore.getState();
    if (store.outgoingAttempt?.requestId !== attempt.requestId) return;
    store.setOutgoingPhase(attempt.requestId, "timedOut", "application");
    store.setCallActionError(
      "Call setup timed out. Cancellation is requested; waiting for the call service before another call can start."
    );
  }, OUTGOING_SETUP_TIMEOUT_MS);
  try {
    const callId = await callApi.make(attempt.number, attempt.accountId, attempt.enableVideo);
    clearTimeout(watchdog);
    const store = useCallStore.getState();
    const pending = store.outgoingAttempt;
    if (pending?.requestId !== attempt.requestId) return;
    if (pending.eventOverflow) {
      store.setOutgoingResolvedId(attempt.requestId, callId);
      await confirmOverflowCancellation(attempt.requestId, callId);
      return;
    }
    const call = store.bindOutgoingCall(attempt.requestId, callId);
    if (!call) return;
    if (pending.phase !== "starting") {
      await hangupCall(callId, pending.cancellationSource);
      return;
    }
    // RTP exists before make returns; apply next-call preferences now, including
    // early media. The SIP event consumer must not replay outgoing preferences.
    clearPendingCallMute(callId);
    if (attempt.muted) void setCallMuted(callId, true, true);
    if (attempt.speakerMuted) void setCallSpeakerMuted(callId, true, true);
  } catch (error) {
    clearTimeout(watchdog);
    const store = useCallStore.getState();
    const pending = store.outgoingAttempt;
    if (pending?.requestId !== attempt.requestId) return;
    const message =
      pending.phase === "starting"
        ? getFriendlyCallError(error)
        : pending.phase === "timedOut"
          ? "Call setup timed out. The call service has now finished; you can try again."
          : null;
    store.failOutgoingCall(attempt.requestId, message);
  }
}

export function cancelOutgoingCall() {
  const store = useCallStore.getState();
  const attempt = store.outgoingAttempt;
  if (attempt?.resolvedCallId !== undefined && attempt.phase === "timedOut") {
    void confirmOverflowCancellation(attempt.requestId, attempt.resolvedCallId, "mainWindow");
  } else if (attempt?.phase === "starting") {
    store.setOutgoingPhase(attempt.requestId, "cancelling", "mainWindow");
  }
}

async function requestHangup(
  callId: number,
  source?: HangupTrigger,
): Promise<HangupCallResult> {
  const store = useCallStore.getState();
  const call = store.activeCalls.find((candidate) => candidate.callId === callId);
  const decline = source === "decline";
  if (
    !Number.isSafeInteger(callId) ||
    callId <= 0 ||
    (!call && !decline) ||
    (decline && call && (call.direction !== "incoming" || call.state !== "ringing")) ||
    call?.state === "disconnected" ||
    store.hangupPendingCallIds.includes(callId) ||
    inFlightHangups.has(callId)
  ) return { status: "ignored" };
  store.setHangupPending(callId, true);
  store.setHangupUnconfirmed(callId, false);
  store.setCallActionError(null);
  const backendRequest = callApi.hangup(callId, source);
  let resolveSettlement!: (outcome: "resolved" | "rejected") => void;
  const settlement = new Promise<"resolved" | "rejected">((resolve) => {
    resolveSettlement = resolve;
  });
  const guard: HangupGuard = {
    decline,
    request: backendRequest,
    timedOut: false,
    settled: false,
    outcome: "pending",
    settlement,
  };
  inFlightHangups.set(callId, guard);
  const guardedRequest = backendRequest
    .then(
      () => {
        guard.outcome = "resolved";
        resolveSettlement("resolved");
      },
      (error: unknown) => {
        guard.outcome = "rejected";
        resolveSettlement("rejected");
        throw error;
      },
    )
    .finally(() => {
      guard.settled = true;
      if (inFlightHangups.get(callId) === guard && guard.timedOut) {
        inFlightHangups.delete(callId);
        const current = useCallStore.getState();
        current.setHangupPending(callId, false);
        current.setHangupUnconfirmed(callId, false);
        clearSettledUnconfirmedError("hangup");
      }
    });
  const result = await settleWithin(
    guardedRequest,
    CALL_ACTION_PENDING_TIMEOUT_MS,
  );
  const current = useCallStore.getState();
  let handledCurrentGuard = false;
  let failureStatus: "timedOut" | "rejected" | null = null;
  if (result.status === "timedOut") {
    if (inFlightHangups.get(callId) === guard) {
      handledCurrentGuard = true;
      if (guard.settled) {
        inFlightHangups.delete(callId);
        current.setHangupPending(callId, false);
        current.setHangupUnconfirmed(callId, false);
        clearSettledUnconfirmedError("hangup");
        failureStatus = guard.outcome === "rejected" ? "rejected" : null;
      } else {
        guard.timedOut = true;
        current.setHangupPending(callId, false);
        current.setHangupUnconfirmed(callId, true);
        failureStatus = "timedOut";
      }
    }
  } else if (inFlightHangups.get(callId) === guard) {
    handledCurrentGuard = true;
    inFlightHangups.delete(callId);
    current.setHangupPending(callId, false);
    current.setHangupUnconfirmed(callId, false);
    failureStatus = result.status === "rejected" ? "rejected" : null;
  }
  if (!handledCurrentGuard) return { status: "confirmed" };
  if (
    failureStatus !== null && !decline &&
    current.activeCalls.some(
      (candidate) => candidate.callId === callId && candidate.state !== "disconnected"
    )
  ) {
    current.setCallActionError(
      failureStatus === "timedOut"
        ? HANGUP_UNCONFIRMED_ERROR
        : "Could not end the call. Try Hang up again."
    );
  }
  if (failureStatus === "timedOut") {
    return { status: "timedOut", settlement: guard.settlement };
  }
  return { status: failureStatus === "rejected" ? "rejected" : "resolved" };
}

export const hangupCall = (callId: number, source?: OutgoingCallAttempt["cancellationSource"]) =>
  requestHangup(callId, source === "application" ? source : undefined);

/** A popup knows the exact call ID but does not have the main window's call list. */
export const declineIncomingCall = (callId: number) => requestHangup(callId, "decline");

async function setMediaControl(
  callId: number,
  kind: MediaControl,
  enabled: boolean,
  allowPreconnect = false
) {
  const store = useCallStore.getState();
  const call = store.activeCalls.find((candidate) => candidate.callId === callId);
  const key = callId + ":" + kind;
  if (
    !call ||
    call.state === "disconnected" ||
    store.callControlPending[key] ||
    inFlightMediaControls.has(key)
  ) return;
  if (!allowPreconnect && call.state !== "connected" && call.state !== "onHold") return;
  const previous = allowPreconnect
    ? false
    : kind === "mute"
      ? call.isMuted
      : kind === "hold"
        ? call.isOnHold
        : getCallSpeakerMute(callId);
  const apply = (value: boolean) => {
    const current = useCallStore.getState();
    if (kind === "mute") {
      current.toggleMute(callId, value);
      if (!allowPreconnect) setPreCallMute(value);
      setPendingCallMute(callId, false);
    } else if (kind === "hold") {
      current.toggleHold(callId, value);
    } else {
      setCallSpeakerMute(callId, value);
      if (!allowPreconnect) setPreCallSpeakerMute(value);
    }
  };
  store.setCallControlPending(key, true);
  store.setCallControlUnconfirmed(key, null);
  // Hold changes become visible when signaling confirms them. Local mute and
  // speaker controls still take effect immediately while their IPC settles.
  if (kind !== "hold") apply(enabled);
  const request =
    kind === "mute"
      ? callApi.mute(callId, enabled)
      : kind === "hold"
        ? callApi.hold(callId, enabled)
        : callApi.setSpeakerMuted(callId, enabled);
  const guard: MediaControlGuard = {
    callId,
    kind,
    target: enabled,
    request,
    timedOut: false,
    settled: false,
    outcome: "pending",
  };
  inFlightMediaControls.set(key, guard);
  const guardedRequest = request
    .then(
      () => {
        guard.outcome = "resolved";
        const live = useCallStore.getState().activeCalls.find(candidate => candidate.callId === callId);
        if (kind === "hold" && inFlightMediaControls.get(key) === guard && live && live.state !== "disconnected") apply(enabled);
      },
      (error: unknown) => {
        guard.outcome = "rejected";
        throw error;
      },
    )
    .finally(() => {
      guard.settled = true;
      if (inFlightMediaControls.get(key) === guard && guard.timedOut) {
        inFlightMediaControls.delete(key);
        const current = useCallStore.getState();
        current.setCallControlPending(key, false);
        current.setCallControlUnconfirmed(key, null);
        clearSettledUnconfirmedError("media");
      }
    });
  const handleRejectedControl = () => {
    const liveCall = useCallStore
      .getState()
      .activeCalls.find((candidate) => candidate.callId === callId);
    if (liveCall && liveCall.state !== "disconnected") {
      if (kind !== "hold") apply(previous);
      useCallStore
        .getState()
        .setCallActionError("Could not change the call audio control. Please try again.");
    }
  };
  const result = await settleWithin(guardedRequest, CALL_ACTION_PENDING_TIMEOUT_MS);
  if (result.status === "timedOut") {
    const current = useCallStore.getState();
    if (inFlightMediaControls.get(key) === guard) {
      if (guard.settled) {
        inFlightMediaControls.delete(key);
        if (guard.outcome === "rejected") handleRejectedControl();
        current.setCallControlPending(key, false);
        current.setCallControlUnconfirmed(key, null);
        clearSettledUnconfirmedError("media");
      } else {
        guard.timedOut = true;
        current.setCallControlPending(key, false);
        current.setCallControlUnconfirmed(key, enabled);
        current.setCallActionError(MEDIA_UNCONFIRMED_ERROR);
      }
    }
    return;
  }
  if (inFlightMediaControls.get(key) !== guard) return;
  inFlightMediaControls.delete(key);
  if (result.status === "rejected") {
    handleRejectedControl();
  }
  useCallStore.getState().setCallControlPending(key, false);
  useCallStore.getState().setCallControlUnconfirmed(key, null);
}

/** Releases only guards whose requested outcome is proven by an authoritative snapshot. */
export function reconcileOutgoingCallGuards(calls: ActiveCall[]): void {
  const activeById = new Map(
    calls
      .filter((call) => call.state !== "disconnected")
      .map((call) => [call.callId, call]),
  );
  const store = useCallStore.getState();

  for (const callId of inFlightHangups.keys()) {
    const call = activeById.get(callId);
    reconcileHangupGuardStatus(
      callId,
      call
        ? { callId: call.callId, state: call.state, direction: call.direction }
        : null,
    );
  }

  for (const [key, guard] of inFlightMediaControls) {
    const call = activeById.get(guard.callId);
    const outcomeProven =
      !call ||
      (guard.kind === "mute" && call.isMuted === guard.target) ||
      (guard.kind === "hold" && call.isOnHold === guard.target);
    if (!outcomeProven || inFlightMediaControls.get(key) !== guard) continue;
    inFlightMediaControls.delete(key);
    store.setCallControlPending(key, false);
    store.setCallControlUnconfirmed(key, null);
    clearSettledUnconfirmedError("media");
  }
}

/** Reconciles one popup-owned Decline guard from the exact-call status IPC. */
export function reconcileHangupGuardStatus(
  callId: number,
  status: IncomingCallStatus | null,
): boolean {
  const guard = inFlightHangups.get(callId);
  // An established call can never be ended by the outstanding Decline.
  // Release its UI guard so a deliberate Hang up remains available.
  const superseded = guard?.decline && status?.callId === callId &&
    (status.state === "connected" || status.state === "onHold" || status.state === "transferring");
  const outcomeProven = superseded ||
    status === null ||
    (status.callId === callId && status.state === "disconnected");
  if (!outcomeProven) return false;

  if (!guard) return true;
  inFlightHangups.delete(callId);
  const store = useCallStore.getState();
  store.setHangupPending(callId, false);
  store.setHangupUnconfirmed(callId, false);
  clearSettledUnconfirmedError("hangup");
  return true;
}

export const setCallMuted = (callId: number, muted: boolean, allowPreconnect = false) =>
  setMediaControl(callId, "mute", muted, allowPreconnect);
export const setCallSpeakerMuted = (callId: number, muted: boolean, allowPreconnect = false) =>
  setMediaControl(callId, "speaker", muted, allowPreconnect);
export const setCallHeld = (callId: number, held: boolean) => setMediaControl(callId, "hold", held);

async function confirmOverflowCancellation(requestId: string, callId: number, source: "mainWindow" | "application" = "application") {
  const store = useCallStore.getState();
  store.setOutgoingPhase(requestId, "cancelling", source);
  try {
    const snapshots = await callApi.getActiveCalls();
    const current = useCallStore.getState();
    if (current.outgoingAttempt?.requestId !== requestId) return;
    const call = snapshots.find(
      (candidate) => candidate.callId === callId && candidate.state !== "disconnected"
    );
    if (!call) {
      current.failOutgoingCall(
        requestId,
        "Call setup could not be confirmed. The call is no longer active."
      );
      return;
    }
    // This exact-ID recovery query is only for buffer overflow, not a general
    // snapshot reconciliation policy (CT-02). Never create a guessed call.
    current.addActiveCall(call);
    const cancellationSource = current.outgoingAttempt.cancellationSource;
    const bound = current.bindOutgoingCall(requestId, callId);
    if (bound) await hangupCall(callId, cancellationSource);
  } catch {
    const current = useCallStore.getState();
    if (current.outgoingAttempt?.requestId !== requestId) return;
    current.setOutgoingPhase(requestId, "timedOut", "application");
    current.setCallActionError(
      "Could not confirm the call state. Retry cancellation before starting another call."
    );
  }
}
