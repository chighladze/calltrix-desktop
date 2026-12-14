import { beforeEach, describe, expect, it } from "vitest";
import type { ActiveCall } from "../types";
import { MAX_DIAL_TARGET_CHARACTERS } from "../utils/dialTarget";
import { useCallStore, type OutgoingCallAttempt } from "./callStore";

function attempt(): OutgoingCallAttempt {
  return { requestId: "draft-1", number: "2002", remoteName: "", accountId: "account-1", enableVideo: false,
    startedAt: "2026-08-03T00:00:00.000Z", muted: false, speakerMuted: false, phase: "starting", events: {} };
}

function activeCall(overrides: Partial<ActiveCall> = {}): ActiveCall {
  return {
    id: "1",
    callId: 1,
    remoteUri: "sip:caller@example.test",
    remoteName: "Caller",
    remoteNumber: "***1234",
    direction: "incoming",
    state: "ringing",
    startedAt: "2026-08-03T00:00:00.000Z",
    connectedAt: null,
    durationSecs: 0,
    isMuted: false,
    isOnHold: false,
    isRecording: false,
    isEncrypted: false,
    inConference: false,
    localVideoEnabled: false,
    remoteOfferedVideo: false,
    videoNegotiated: false,
    accountId: "account-1",
    ...overrides,
  };
}

describe("callStore", () => {
  beforeEach(() => {
    useCallStore.setState(useCallStore.getInitialState(), true);
  });

  it("does not duplicate or regress an existing call", () => {
    const store = useCallStore.getState();
    store.addActiveCall(activeCall());
    store.updateCallState(1, "connecting");
    store.addActiveCall(activeCall({ state: "ringing" }));

    expect(useCallStore.getState().activeCalls).toHaveLength(1);
    expect(useCallStore.getState().activeCalls[0]?.state).toBe("connecting");
  });

  it("keeps independently active call identifiers", () => {
    const store = useCallStore.getState();
    store.addActiveCall(activeCall({ callId: 1 }));
    store.addActiveCall(activeCall({ callId: 2, id: "2" }));

    expect(useCallStore.getState().activeCalls.map((call) => call.callId)).toEqual([
      1,
      2,
    ]);
  });

  it("bounds dial input changes and appended digits", () => {
    const store = useCallStore.getState();
    store.setDialInput("1".repeat(MAX_DIAL_TARGET_CHARACTERS + 20));
    store.appendDialDigit("2");

    expect(useCallStore.getState().dialInput).toHaveLength(
      MAX_DIAL_TARGET_CHARACTERS,
    );
    expect(useCallStore.getState().dialInput).toBe(
      "1".repeat(MAX_DIAL_TARGET_CHARACTERS),
    );
  });

  it("clears only the submitted outgoing draft on disconnect", () => {
    const store = useCallStore.getState();
    store.setDialInput(" (200) 2 ");
    store.beginOutgoingCall(attempt());
    store.bindOutgoingCall("draft-1", 41);
    expect(useCallStore.getState().dialInputOwnerCallId).toBe(41);
    store.updateCallState(42, "disconnected");
    expect(useCallStore.getState().dialInput).toBe(" (200) 2 ");
    store.updateCallState(41, "disconnected");
    expect(useCallStore.getState()).toMatchObject({ dialInput: "", dialInputOwnerCallId: null, dialInputOwnerRequestId: null });
  });

  it.each(["set", "append", "backspace", "clear"])("preserves newer input after the %s edit releases ownership", edit => {
    const store = useCallStore.getState();
    store.setDialInput("2002"); store.beginOutgoingCall(attempt()); store.bindOutgoingCall("draft-1", 41);
    if (edit === "set") store.setDialInput("2002");
    if (edit === "append") store.appendDialDigit("3");
    if (edit === "backspace") store.backspaceDialInput();
    if (edit === "clear") { store.clearDialInput(); store.setDialInput("3003"); }
    const draft = useCallStore.getState().dialInput;
    store.updateCallState(41, "disconnected"); store.removeActiveCall(41);
    expect(useCallStore.getState().dialInput).toBe(draft);
    expect(useCallStore.getState().dialInputOwnerCallId).toBeNull();
  });

  it("does not reclaim an edited draft when the outgoing command binds late", () => {
    const store = useCallStore.getState();
    store.setDialInput("2002"); store.beginOutgoingCall(attempt());
    store.setDialInput("3003"); store.setDialInput("2002");
    store.bindOutgoingCall("draft-1", 41); store.updateCallState(41, "disconnected");
    expect(useCallStore.getState()).toMatchObject({ dialInput: "2002", dialInputOwnerCallId: null, dialInputOwnerRequestId: null });
  });

  it("releases failed setup ownership while retaining the draft for retry", () => {
    const store = useCallStore.getState();
    store.setDialInput("2002"); store.beginOutgoingCall(attempt()); store.failOutgoingCall("draft-1", "Could not call.");
    expect(useCallStore.getState()).toMatchObject({ dialInput: "2002", dialInputOwnerCallId: null, dialInputOwnerRequestId: null });
  });

  it("clears an unchanged draft if terminal evidence arrives before call binding", () => {
    const store = useCallStore.getState();
    store.setDialInput("2002"); store.beginOutgoingCall(attempt()); store.recordOutgoingCallEvent(41, "disconnected");
    expect(store.bindOutgoingCall("draft-1", 41)).toBeNull();
    expect(useCallStore.getState()).toMatchObject({ dialInput: "", dialInputOwnerCallId: null, dialInputOwnerRequestId: null });
  });

  it("clears owned input only for an applied authoritative removal snapshot", () => {
    const store = useCallStore.getState();
    store.setDialInput("2002"); store.beginOutgoingCall(attempt()); store.bindOutgoingCall("draft-1", 41);
    const staleRevision = useCallStore.getState().callRevision;
    store.updateCallState(41, "connected");
    expect(store.syncActiveCalls([], { sequence: 1, startedRevision: staleRevision }, 0).applied).toBe(false);
    expect(useCallStore.getState().dialInput).toBe("2002");
    store.syncActiveCalls([], { sequence: 2, startedRevision: useCallStore.getState().callRevision }, 0);
    expect(useCallStore.getState()).toMatchObject({ dialInput: "", dialInputOwnerCallId: null });
  });

  it("never claims unrelated dial input from incoming or recovered calls", () => {
    const store = useCallStore.getState();
    store.setDialInput("2002");
    store.addActiveCall(activeCall({ remoteNumber: "2002", direction: "outgoing" }));
    store.updateCallState(1, "disconnected");
    store.clearActiveCalls();
    expect(useCallStore.getState()).toMatchObject({ dialInput: "2002", dialInputOwnerCallId: null, dialInputOwnerRequestId: null });
  });

  it("rejects a snapshot when an unknown-ID event advances the global epoch", () => {
    const store = useCallStore.getState();
    const staleRequest = {
      sequence: 1,
      startedRevision: store.callRevision,
    };
    store.updateCallState(42, "connected");

    const stale = useCallStore
      .getState()
      .syncActiveCalls([activeCall({ state: "dialing" })], staleRequest, 0);
    expect(stale.applied).toBe(false);
    expect(useCallStore.getState().activeCalls).toEqual([]);

    const current = useCallStore.getState();
    const fresh = current.syncActiveCalls(
      [activeCall({ state: "connected" })],
      { sequence: 2, startedRevision: current.callRevision },
      0,
    );
    expect(fresh.applied).toBe(true);
    expect(useCallStore.getState().activeCalls[0]?.state).toBe("connected");
  });

  it("keeps pending dial separate while a fresh empty snapshot clears call pending state", () => {
    const store = useCallStore.getState();
    expect(
      store.beginOutgoingCall({
        requestId: "request-1",
        number: "2002",
        remoteName: "",
        accountId: "account-1",
        enableVideo: false,
        startedAt: "2026-08-03T00:00:00.000Z",
        muted: false,
        speakerMuted: false,
        phase: "starting",
        events: {},
      }),
    ).toBe(true);
    store.addActiveCall(activeCall());
    store.setAnswerPending(1, true);
    store.setHangupPending(1, true);
    store.setCallControlPending("1:mute", true);
    const before = useCallStore.getState();

    before.syncActiveCalls(
      [],
      { sequence: 1, startedRevision: before.callRevision },
      0,
    );

    const after = useCallStore.getState();
    expect(after.activeCalls).toEqual([]);
    expect(after.outgoingAttempt?.requestId).toBe("request-1");
    expect(after.answerPendingCallIds).toEqual([]);
    expect(after.hangupPendingCallIds).toEqual([]);
    expect(after.callControlPending).toEqual({});
  });

  it("records terminal snapshot evidence before a late outgoing bind", () => {
    const store = useCallStore.getState();
    store.beginOutgoingCall({
      requestId: "request-2",
      number: "2002",
      remoteName: "",
      accountId: "account-1",
      enableVideo: false,
      startedAt: "2026-08-03T00:00:00.000Z",
      muted: false,
      speakerMuted: false,
      phase: "starting",
      events: {},
    });
    store.recordOutgoingCallEvent(42, "dialing");
    store.addActiveCall(activeCall({ callId: 42, state: "dialing" }));
    const before = useCallStore.getState();
    before.syncActiveCalls(
      [],
      { sequence: 1, startedRevision: before.callRevision },
      0,
    );

    expect(useCallStore.getState().outgoingAttempt?.events[42]?.state).toBe(
      "disconnected",
    );
    expect(useCallStore.getState().bindOutgoingCall("request-2", 42)).toBeNull();
    expect(useCallStore.getState().activeCalls).toEqual([]);
  });

  it("clears answer pending when an authoritative snapshot leaves ringing", () => {
    const store = useCallStore.getState();
    store.addActiveCall(
      activeCall({ direction: "incoming", state: "ringing" }),
    );
    store.setAnswerPending(1, true);
    const before = useCallStore.getState();

    before.syncActiveCalls(
      [
        activeCall({
          direction: "incoming",
          state: "connecting",
        }),
      ],
      { sequence: 1, startedRevision: before.callRevision },
      0,
    );

    expect(useCallStore.getState().answerPendingCallIds).toEqual([]);
    expect(useCallStore.getState().activeCalls[0]?.state).toBe("connecting");
  });
});
