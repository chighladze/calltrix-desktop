import { create } from "zustand";
import type { ActiveCall, CallActionSource, CallMediaSecurity, CallState, CallStateEvent } from "../types";
import { SECURE_AUDIO_NEGOTIATION_FAILED } from "../utils/callErrorPresentation";
import {
  reconcileActiveCallSnapshot,
  type ActiveCallReconciliationResult,
  type ActiveCallSnapshotRequest,
} from "../utils/activeCallReconciliation";
import { limitDialTarget } from "../utils/dialTarget";

type CancellationSource = Extract<CallActionSource, "mainWindow" | "application">;
type OutgoingCallEvidence = Partial<ActiveCall> & Pick<CallStateEvent, "mediaError">;

export interface OutgoingCallAttempt {
  requestId: string;
  number: string;
  remoteName: string;
  accountId: string;
  enableVideo: boolean;
  startedAt: string;
  muted: boolean;
  speakerMuted: boolean;
  phase: "starting" | "cancelling" | "timedOut";
  cancellationSource?: CancellationSource;
  eventOverflow?: boolean;
  resolvedCallId?: number;
  events: Record<number, OutgoingCallEvidence & { state: CallState }>;
}

const SETUP_STATE_RANK: Partial<Record<CallState, number>> = {
  idle: 0,
  dialing: 1,
  ringing: 2,
  early: 3,
  connecting: 4,
};

function latestSetupState(previous: CallState | undefined, next: CallState): CallState {
  if (!previous || next === "disconnected") return next;
  if (previous === "disconnected") return previous;
  const before = SETUP_STATE_RANK[previous];
  const after = SETUP_STATE_RANK[next];
  // Before identity binding, an older setup poll must not undo connection.
  // Connected/onHold remain reversible; their full freshness policy is CT-02.
  if (after !== undefined && (before === undefined || before > after)) return previous;
  return next;
}

interface CallStore {
  // State
  activeCalls: ActiveCall[];
  callRevision: number;
  dialInput: string;
  dialInputOwnerCallId: number | null;
  dialInputOwnerRequestId: string | null;
  dtmfInput: string;
  outgoingAttempt: OutgoingCallAttempt | null;
  callActionError: string | null;
  answerPendingCallIds: number[];
  answerUnconfirmedCallIds: number[];
  hangupPendingCallIds: number[];
  hangupUnconfirmedCallIds: number[];
  callControlPending: Record<string, boolean>;
  callControlUnconfirmed: Record<string, boolean>;
  setCallControlPending: (key: string, pending: boolean) => void;
  setCallControlUnconfirmed: (key: string, target: boolean | null) => void;

  beginOutgoingCall: (attempt: OutgoingCallAttempt) => boolean;
  recordOutgoingCallEvent: (callId: number, state: CallState, media?: OutgoingCallEvidence) => void;
  bindOutgoingCall: (requestId: string, callId: number) => ActiveCall | null;
  setOutgoingPhase: (requestId: string, phase: OutgoingCallAttempt["phase"], source: CancellationSource) => void;
  setOutgoingResolvedId: (requestId: string, callId: number) => void;
  failOutgoingCall: (requestId: string, error: string | null) => void;
  setCallActionError: (error: string | null) => void;
  setAnswerPending: (callId: number, pending: boolean) => void;
  setAnswerUnconfirmed: (callId: number, unconfirmed: boolean) => void;
  setHangupPending: (callId: number, pending: boolean) => void;
  setHangupUnconfirmed: (callId: number, unconfirmed: boolean) => void;

  // Actions
  setDialInput: (input: string) => void;
  appendDialDigit: (digit: string) => void;
  clearDialInput: () => void;
  backspaceDialInput: () => void;
  setDtmfInput: (input: string) => void;
  addActiveCall: (call: ActiveCall) => void;
  removeActiveCall: (callId: number) => void;
  updateCallState: (callId: number, state: CallState, mediaSecurity?: CallMediaSecurity) => void;
  markRemoteMediaStarted: (callId: number) => void;
  syncActiveCalls: (
    calls: ActiveCall[],
    request: ActiveCallSnapshotRequest,
    lastAppliedSequence: number,
  ) => ActiveCallReconciliationResult;
  toggleMute: (callId: number, muted: boolean) => void;
  toggleHold: (callId: number, onHold: boolean) => void;
  toggleRecording: (callId: number, recording: boolean) => void;
  setConferenceState: (callId: number, inConference: boolean) => void;
  updateCallVideoState: (
    callId: number,
    video: Partial<Pick<ActiveCall, "localVideoEnabled" | "remoteOfferedVideo" | "videoNegotiated">>
  ) => void;
  clearActiveCalls: () => void;
}

function bumpCallRevision(state: CallStore) {
  return { callRevision: state.callRevision + 1 };
}

function callIdFromControlKey(key: string): number | null {
  const separator = key.indexOf(":");
  const callId = Number(separator === -1 ? key : key.slice(0, separator));
  return Number.isSafeInteger(callId) && callId > 0 ? callId : null;
}

function clearCallOwnedInput(state: CallStore, callId: number): Partial<CallStore> {
  return state.dialInputOwnerCallId === callId
    ? { dialInput: "", dialInputOwnerCallId: null, dialInputOwnerRequestId: null }
    : {};
}

export const useCallStore = create<CallStore>((set, get) => ({
  activeCalls: [],
  callRevision: 0,
  dialInput: "",
  dialInputOwnerCallId: null,
  dialInputOwnerRequestId: null,
  dtmfInput: "",
  outgoingAttempt: null,
  callActionError: null,
  answerPendingCallIds: [],
  answerUnconfirmedCallIds: [],
  hangupPendingCallIds: [],
  hangupUnconfirmedCallIds: [],
  callControlPending: {},
  callControlUnconfirmed: {},
  setCallControlPending: (key, pending) =>
    set((current) => {
      const callControlPending = { ...current.callControlPending };
      if (pending) callControlPending[key] = true;
      else delete callControlPending[key];
      const callId = callIdFromControlKey(key);
      return {
        callControlPending,
        ...(callId === null ? {} : bumpCallRevision(current)),
      };
    }),
  setCallControlUnconfirmed: (key, target) =>
    set((current) => {
      const callControlUnconfirmed = { ...current.callControlUnconfirmed };
      if (target === null) delete callControlUnconfirmed[key];
      else callControlUnconfirmed[key] = target;
      const callId = callIdFromControlKey(key);
      return {
        callControlUnconfirmed,
        ...(callId === null ? {} : bumpCallRevision(current)),
      };
    }),

  markRemoteMediaStarted: (callId) => set(current => ({
    activeCalls: current.activeCalls.map(call => call.callId === callId ? { ...call, remoteMediaStarted: true } : call),
    ...bumpCallRevision(current),
  })),

  beginOutgoingCall: (attempt) => {
    if (get().outgoingAttempt || get().activeCalls.some((call) => call.state !== "disconnected"))
      return false;
    set((current) => ({
      outgoingAttempt: attempt,
      // Claim only the submitted draft. Any later edit releases ownership,
      // including an edit that restores the same characters before IPC resolves.
      dialInputOwnerRequestId: current.dialInput.trim().replace(/[\t\n\v\f\r ()-]/g, "") === attempt.number
        ? attempt.requestId : null,
      dialInputOwnerCallId: null,
      callActionError: null,
      ...bumpCallRevision(current),
    }));
    return true;
  },

  recordOutgoingCallEvent: (callId, state, media = {}) =>
    set((current) => {
      const attempt = current.outgoingAttempt;
      if (!attempt || (attempt.resolvedCallId !== undefined && attempt.resolvedCallId !== callId))
        return current;
      const previous = attempt.events[callId];
      // Retain terminal evidence until the exact matching command resolves,
      // including after the normal ended-call view has been removed.
      if (previous?.state === "disconnected" &&
        (state !== "disconnected" || !media.mediaError || previous.mediaError)) return current;
      if (!previous && Object.keys(attempt.events).length >= 64) {
        return {
          outgoingAttempt: { ...attempt, eventOverflow: true },
          ...bumpCallRevision(current),
        };
      }
      return {
        ...bumpCallRevision(current),
        outgoingAttempt: {
          ...attempt,
          events: {
            ...attempt.events,
            [callId]: {
              ...previous,
              ...media,
              state: latestSetupState(previous?.state, state),
              connectedAt:
                previous?.connectedAt ?? (state === "connected" ? new Date().toISOString() : null),
            },
          },
        },
      };
    }),

  bindOutgoingCall: (requestId, callId) => {
    const current = get();
    const attempt = current.outgoingAttempt;
    if (attempt?.requestId !== requestId) return null;
    const event = attempt.events[callId];
    const existing = current.activeCalls.find((call) => call.callId === callId);
    if (event?.state === "disconnected" || existing?.state === "disconnected") {
      set({
        ...(current.dialInputOwnerRequestId === requestId
          ? { dialInput: "", dialInputOwnerRequestId: null, dialInputOwnerCallId: null } : {}),
        outgoingAttempt: null,
        activeCalls: current.activeCalls.filter((call) => call.callId !== callId),
        callActionError:
          attempt.phase === "starting"
            ? event?.mediaError === "secureAudioNegotiationFailed"
              ? SECURE_AUDIO_NEGOTIATION_FAILED
              : "The call ended before setup completed."
            : current.callActionError,
        ...bumpCallRevision(current),
      });
      return null;
    }
    const observedState = event ? latestSetupState(existing?.state, event.state) : existing?.state;
    const call: ActiveCall = existing
      ? {
          ...existing,
          ...(!existing.mediaSecurity && event?.mediaSecurity && {
            mediaSecurity: event.mediaSecurity,
            isEncrypted: event.mediaSecurity === "tlsSrtp",
          }),
          state: observedState ?? existing.state,
          connectedAt: existing.connectedAt ?? event?.connectedAt ?? null,
          isOnHold: (observedState ?? existing.state) === "onHold",
        }
      : {
          id: String(callId),
          callId,
          remoteUri: "sip:" + attempt.number,
          remoteName: attempt.remoteName,
          remoteNumber: attempt.number,
          direction: "outgoing",
          startedAt: attempt.startedAt,
          connectedAt: null,
          durationSecs: 0,
          isMuted: attempt.muted,
          isOnHold: false,
          isRecording: false,
          isEncrypted: false,
          inConference: false,
          localVideoEnabled: attempt.enableVideo,
          remoteOfferedVideo: false,
          videoNegotiated: false,
          accountId: attempt.accountId,
          ...event,
          state: event?.state ?? "dialing",
          ...(event ? { isOnHold: event.state === "onHold" } : {}),
        };
    set({
      outgoingAttempt: null,
      ...(current.dialInputOwnerRequestId === requestId
        ? { dialInputOwnerRequestId: null, dialInputOwnerCallId: call.direction === "outgoing" ? callId : null } : {}),
      activeCalls: existing
        ? current.activeCalls.map((existingCall) =>
            existingCall.callId === callId ? call : existingCall
          )
        : [...current.activeCalls, call],
      ...bumpCallRevision(current),
    });
    return call;
  },

  setOutgoingResolvedId: (requestId, resolvedCallId) =>
    set((current) =>
      current.outgoingAttempt?.requestId === requestId
        ? {
            outgoingAttempt: {
              ...current.outgoingAttempt,
              resolvedCallId,
              events: current.outgoingAttempt.events[resolvedCallId]
                ? { [resolvedCallId]: current.outgoingAttempt.events[resolvedCallId] }
                : {},
            },
            ...bumpCallRevision(current),
          }
        : current
    ),
  setOutgoingPhase: (requestId, phase, source) =>
    set((current) =>
      current.outgoingAttempt?.requestId === requestId
        ? {
            outgoingAttempt: {
              ...current.outgoingAttempt, phase,
              // A manual retry can initiate the first actual hangup after an
              // automatic state lookup failed. A later watchdog never replaces it.
              cancellationSource: current.outgoingAttempt.cancellationSource === "mainWindow" ? "mainWindow" : source,
            },
            ...bumpCallRevision(current),
          }
        : current
    ),
  failOutgoingCall: (requestId, error) =>
    set((current) =>
      current.outgoingAttempt?.requestId === requestId
        ? {
            outgoingAttempt: null,
            ...(current.dialInputOwnerRequestId === requestId
              ? { dialInputOwnerRequestId: null } : {}),
            callActionError: error,
            ...bumpCallRevision(current),
          }
        : current
    ),
  setCallActionError: (callActionError) => set({ callActionError }),
  setAnswerPending: (callId, pending) =>
    set((current) => ({
      answerPendingCallIds: pending
        ? [...new Set([...current.answerPendingCallIds, callId])]
        : current.answerPendingCallIds.filter((id) => id !== callId),
      ...bumpCallRevision(current),
    })),
  setAnswerUnconfirmed: (callId, unconfirmed) =>
    set((current) => ({
      answerUnconfirmedCallIds: unconfirmed
        ? [...new Set([...current.answerUnconfirmedCallIds, callId])]
        : current.answerUnconfirmedCallIds.filter((id) => id !== callId),
      ...bumpCallRevision(current),
    })),
  setHangupPending: (callId, pending) =>
    set((current) => ({
      hangupPendingCallIds: pending
        ? [...new Set([...current.hangupPendingCallIds, callId])]
        : current.hangupPendingCallIds.filter((id) => id !== callId),
      ...bumpCallRevision(current),
    })),
  setHangupUnconfirmed: (callId, unconfirmed) =>
    set((current) => ({
      hangupUnconfirmedCallIds: unconfirmed
        ? [...new Set([...current.hangupUnconfirmedCallIds, callId])]
        : current.hangupUnconfirmedCallIds.filter((id) => id !== callId),
      ...bumpCallRevision(current),
    })),

  setDialInput: (input) => set({ dialInput: limitDialTarget(input), dialInputOwnerCallId: null, dialInputOwnerRequestId: null }),

  appendDialDigit: (digit) =>
    set((state) => ({ dialInput: limitDialTarget(state.dialInput + digit), dialInputOwnerCallId: null, dialInputOwnerRequestId: null })),

  clearDialInput: () => set({ dialInput: "", dialInputOwnerCallId: null, dialInputOwnerRequestId: null }),

  backspaceDialInput: () => set((state) => ({ dialInput: state.dialInput.slice(0, -1), dialInputOwnerCallId: null, dialInputOwnerRequestId: null })),

  setDtmfInput: (input) => set({ dtmfInput: input }),

  addActiveCall: (call) =>
    set((state) => {
      if (state.activeCalls.some((existing) => existing.callId === call.callId)) {
        return state;
      }

      return {
        activeCalls: [...state.activeCalls, call],
        ...bumpCallRevision(state),
      };
    }),

  removeActiveCall: (callId) =>
    set((state) => ({
      ...clearCallOwnedInput(state, callId),
      activeCalls: state.activeCalls.filter((c) => c.callId !== callId),
      answerPendingCallIds: state.answerPendingCallIds.filter((id) => id !== callId),
      answerUnconfirmedCallIds: state.answerUnconfirmedCallIds.filter((id) => id !== callId),
      hangupPendingCallIds: state.hangupPendingCallIds.filter((id) => id !== callId),
      hangupUnconfirmedCallIds: state.hangupUnconfirmedCallIds.filter((id) => id !== callId),
      callControlPending: Object.fromEntries(
        Object.entries(state.callControlPending).filter(
          ([key]) => callIdFromControlKey(key) !== callId,
        ),
      ),
      callControlUnconfirmed: Object.fromEntries(
        Object.entries(state.callControlUnconfirmed).filter(
          ([key]) => callIdFromControlKey(key) !== callId,
        ),
      ),
      ...bumpCallRevision(state),
    })),

  updateCallState: (callId, newState, mediaSecurity) =>
    set((state) => {
      const existing = state.activeCalls.find((call) => call.callId === callId);
      const nextState = latestSetupState(existing?.state, newState);
      const connectedAt =
        nextState === "connected" && !existing?.connectedAt
          ? new Date().toISOString()
          : existing?.connectedAt;
      return {
        ...(nextState === "disconnected" ? clearCallOwnedInput(state, callId) : {}),
        answerPendingCallIds:
          nextState !== "ringing"
            ? state.answerPendingCallIds.filter((id) => id !== callId)
            : state.answerPendingCallIds,
        hangupPendingCallIds:
          nextState === "disconnected"
            ? state.hangupPendingCallIds.filter((id) => id !== callId)
            : state.hangupPendingCallIds,
        callControlPending:
          nextState === "disconnected"
            ? Object.fromEntries(
                Object.entries(state.callControlPending).filter(
                  ([key]) => callIdFromControlKey(key) !== callId,
                ),
              )
            : state.callControlPending,
        activeCalls: state.activeCalls.map((call) =>
          call.callId === callId && call.state !== "disconnected"
            ? {
                ...call,
                state: nextState,
                ...(mediaSecurity && { mediaSecurity, isEncrypted: mediaSecurity === "tlsSrtp" }),
                connectedAt: connectedAt ?? null,
                isOnHold: nextState === "onHold",
              }
            : call
        ),
        ...bumpCallRevision(state),
      };
    }),

  syncActiveCalls: (backendCalls, request, lastAppliedSequence) => {
    let result!: ActiveCallReconciliationResult;
    set((state) => {
      result = reconcileActiveCallSnapshot({
        currentCalls: state.activeCalls,
        snapshotCalls: backendCalls,
        currentRevision: state.callRevision,
        pendingControls: state.callControlPending,
        request,
        lastAppliedSequence,
      });
      if (!result.applied) return state;
      const activeIds = new Set(result.activeCalls.map((call) => call.callId));
      let outgoingAttempt = state.outgoingAttempt;
      if (outgoingAttempt) {
        const observedIds = new Set<number>([
          ...result.removedCallIds,
          ...Object.keys(outgoingAttempt.events).map(Number),
        ]);
        if (outgoingAttempt.resolvedCallId !== undefined) {
          observedIds.add(outgoingAttempt.resolvedCallId);
        }
        const terminalIds = [...observedIds].filter(
          (callId) => Number.isSafeInteger(callId) && !activeIds.has(callId),
        );
        if (terminalIds.length > 0) {
          const events = { ...outgoingAttempt.events };
          for (const callId of terminalIds) {
            events[callId] = { ...events[callId], state: "disconnected" };
          }
          outgoingAttempt = { ...outgoingAttempt, events };
        }
      }
      return {
        activeCalls: result.activeCalls,
        ...(state.dialInputOwnerCallId !== null && !activeIds.has(state.dialInputOwnerCallId)
          ? clearCallOwnedInput(state, state.dialInputOwnerCallId) : {}),
        outgoingAttempt,
        answerPendingCallIds: state.answerPendingCallIds.filter((id) =>
          result.activeCalls.some(
            (call) =>
              call.callId === id &&
              call.direction === "incoming" &&
              call.state === "ringing",
          )
        ),
        hangupPendingCallIds: state.hangupPendingCallIds.filter((id) => activeIds.has(id)),
        callControlPending: Object.fromEntries(
          Object.entries(state.callControlPending).filter(([key]) => {
            const callId = callIdFromControlKey(key);
            return callId === null || activeIds.has(callId);
          }),
        ),
      };
    });
    return result;
  },

  toggleMute: (callId, muted) =>
    set((state) => ({
      activeCalls: state.activeCalls.map((c) =>
        c.callId === callId ? { ...c, isMuted: muted } : c
      ),
      ...bumpCallRevision(state),
    })),

  toggleHold: (callId, onHold) =>
    set((state) => ({
      activeCalls: state.activeCalls.map((c) =>
        c.callId === callId
          ? { ...c, isOnHold: onHold, state: onHold ? "onHold" : ("connected" as CallState) }
          : c
      ),
      ...bumpCallRevision(state),
    })),

  toggleRecording: (callId, recording) =>
    set((state) => ({
      activeCalls: state.activeCalls.map((c) =>
        c.callId === callId ? { ...c, isRecording: recording } : c
      ),
      ...bumpCallRevision(state),
    })),

  setConferenceState: (callId, inConference) =>
    set((state) => ({
      activeCalls: state.activeCalls.map((c) => (c.callId === callId ? { ...c, inConference } : c)),
      ...bumpCallRevision(state),
    })),

  updateCallVideoState: (callId, video) =>
    set((state) => ({
      activeCalls: state.activeCalls.map((c) => (c.callId === callId ? { ...c, ...video } : c)),
      ...bumpCallRevision(state),
    })),

  clearActiveCalls: () =>
    set({
      activeCalls: [],
      dialInputOwnerCallId: null,
      dialInputOwnerRequestId: null,
      callRevision: 0,
      answerPendingCallIds: [],
      answerUnconfirmedCallIds: [],
      hangupPendingCallIds: [],
      hangupUnconfirmedCallIds: [],
      callControlPending: {},
      callControlUnconfirmed: {},
    }),
}));
