import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useCallStore } from "../store/callStore";
import type { ActiveCall } from "../types";
import { callApi } from "./api";
import {
  answerIncomingCall,
  getIncomingAnswerError,
  INCOMING_ANSWER_PENDING_TIMEOUT_MS,
  reconcileIncomingAnswerGuardStatus,
  reconcileIncomingAnswerGuards,
  resolvePrimaryCallAction,
  shouldKeepIncomingAnswerError,
} from "./incomingCallAnswer";

vi.mock("./api", () => ({
  callApi: {
    answer: vi.fn(),
  },
}));

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function activeCall(overrides: Partial<ActiveCall> = {}): ActiveCall {
  return {
    id: "1",
    callId: 1,
    remoteUri: "sip:caller@example.test",
    remoteName: "Caller",
    remoteNumber: "***1234",
    direction: "outgoing",
    state: "connected",
    startedAt: "2026-08-03T00:00:00.000Z",
    connectedAt: "2026-08-03T00:00:01.000Z",
    durationSecs: 1,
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

describe("resolvePrimaryCallAction", () => {
  it("prioritizes a ringing incoming call over another active call", () => {
    expect(
      resolvePrimaryCallAction([
        activeCall({ callId: 10 }),
        activeCall({ callId: 11, direction: "incoming", state: "ringing" }),
      ]),
    ).toEqual({ kind: "answer", callId: 11 });
  });

  it("hangs up a non-ringing active call and otherwise places a call", () => {
    expect(resolvePrimaryCallAction([activeCall({ callId: 20 })])).toEqual({
      kind: "hangup",
      callId: 20,
    });
    expect(resolvePrimaryCallAction([])).toEqual({ kind: "call" });
  });
});

describe("incoming Answer feedback", () => {
  it("maps technical failures to privacy-safe retry messages", () => {
    expect(getIncomingAnswerError("RTP start failed: device details")).toContain(
      "audio devices",
    );
    expect(getIncomingAnswerError("Call 77 is not ringing")).toBe(
      "This incoming call is no longer available.",
    );
    expect(getIncomingAnswerError("Incoming call answer did not respond in time")).toContain(
      "still being confirmed",
    );
    expect(getIncomingAnswerError("sensitive backend detail")).toBe(
      "Could not answer the incoming call. Please try again.",
    );
  });

  it("keeps a retryable error only for the same ringing call", () => {
    expect(shouldKeepIncomingAnswerError(42, 42)).toBe(true);
    expect(shouldKeepIncomingAnswerError(42, 43)).toBe(false);
    expect(shouldKeepIncomingAnswerError(42, undefined)).toBe(false);
  });
});

describe("answerIncomingCall", () => {
  beforeEach(() => {
    vi.mocked(callApi.answer).mockReset();
    useCallStore.setState(useCallStore.getInitialState(), true);
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("does not attach to an in-progress answer for another call", async () => {
    vi.mocked(callApi.answer).mockRejectedValueOnce("Call 43 answer is already in progress");
    await expect(answerIncomingCall(42)).rejects.toBe("Call 43 answer is already in progress");
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);
  });

  it("shares one in-flight IPC request and allows a later retry", async () => {
    let resolveFirst: (() => void) | undefined;
    vi.mocked(callApi.answer)
      .mockImplementationOnce(
        () =>
          new Promise<void>((resolve) => {
            resolveFirst = resolve;
          }),
      )
      .mockResolvedValueOnce(undefined);

    const first = answerIncomingCall(42, "hotkey");
    const duplicate = answerIncomingCall(42);
    expect(first).toBe(duplicate);
    await vi.waitFor(() => expect(callApi.answer).toHaveBeenCalledTimes(1));
    expect(callApi.answer).toHaveBeenCalledWith(42, false, "hotkey", { microphoneMuted: false, speakerMuted: false });

    resolveFirst?.();
    await first;
    await answerIncomingCall(42);

    expect(callApi.answer).toHaveBeenCalledTimes(2);
    expect(callApi.answer).toHaveBeenLastCalledWith(42, false, undefined, { microphoneMuted: false, speakerMuted: false });
  });

  it("bounds visible pending while retaining the answer safety guard", async () => {
    vi.useFakeTimers();
    let resolveBackend: (() => void) | undefined;
    vi.mocked(callApi.answer)
      .mockImplementationOnce(
        () =>
          new Promise<void>((resolve) => {
            resolveBackend = resolve;
          }),
      )
      .mockResolvedValueOnce(undefined);

    const first = answerIncomingCall(42);
    const rejection = expect(first).rejects.toThrow("did not respond");
    await Promise.resolve();
    await vi.advanceTimersByTimeAsync(INCOMING_ANSWER_PENDING_TIMEOUT_MS);
    await rejection;
    expect(useCallStore.getState().answerPendingCallIds).toEqual([]);
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([42]);

    const duplicate = answerIncomingCall(42);
    expect(duplicate).toBe(first);
    await expect(duplicate).rejects.toThrow("did not respond");
    expect(callApi.answer).toHaveBeenCalledTimes(1);

    resolveBackend?.();
    for (let index = 0; index < 6; index += 1) {
      await Promise.resolve();
    }
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);
    await answerIncomingCall(42);
    expect(callApi.answer).toHaveBeenCalledTimes(2);
  });

  it("keeps setup states guarded and releases only on an established Answer state", async () => {
    vi.useFakeTimers();
    const firstBackend = deferred<void>();
    const secondBackend = deferred<void>();
    vi.mocked(callApi.answer)
      .mockReturnValueOnce(firstBackend.promise)
      .mockReturnValueOnce(secondBackend.promise);

    const first = answerIncomingCall(42);
    const rejection = expect(first).rejects.toThrow("did not respond");
    await Promise.resolve();
    await vi.advanceTimersByTimeAsync(INCOMING_ANSWER_PENDING_TIMEOUT_MS);
    await rejection;
    reconcileIncomingAnswerGuards([
      activeCall({ callId: 42, direction: "incoming", state: "ringing" }),
    ]);
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([42]);

    reconcileIncomingAnswerGuards([
      activeCall({ callId: 42, direction: "incoming", state: "connecting" }),
    ]);
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([42]);
    reconcileIncomingAnswerGuards([
      activeCall({ callId: 42, direction: "incoming", state: "connected" }),
    ]);
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);
    const second = answerIncomingCall(42);
    firstBackend.resolve();
    await Promise.resolve();
    expect(useCallStore.getState().answerPendingCallIds).toEqual([42]);
    secondBackend.resolve();
    await second;
  });

  it("keeps a timed-out Answer guarded through connecting and ringing until rejection", async () => {
    vi.useFakeTimers();
    const firstBackend = deferred<void>();
    vi.mocked(callApi.answer).mockReturnValueOnce(firstBackend.promise).mockResolvedValueOnce();

    const first = answerIncomingCall(42);
    const timeout = expect(first).rejects.toThrow("did not respond");
    await Promise.resolve();
    await vi.advanceTimersByTimeAsync(INCOMING_ANSWER_PENDING_TIMEOUT_MS);
    await timeout;

    expect(
      reconcileIncomingAnswerGuardStatus(42, {
        callId: 42,
        direction: "incoming",
        state: "connecting",
      }),
    ).toBe(false);
    expect(
      reconcileIncomingAnswerGuardStatus(42, {
        callId: 42,
        direction: "incoming",
        state: "ringing",
      }),
    ).toBe(false);
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([42]);

    firstBackend.reject(new Error("Synthetic late Answer rejection"));
    for (let index = 0; index < 6; index += 1) await Promise.resolve();
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);

    await answerIncomingCall(42);
    expect(callApi.answer).toHaveBeenCalledTimes(2);
  });
});
