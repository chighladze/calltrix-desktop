import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import accountFixture from "../../tests/contract/account.json";
import callFixture from "../../tests/contract/active_call.json";
import { useAccountStore } from "../store/accountStore";
import { useCallStore } from "../store/callStore";
import type { Account, ActiveCall } from "../types";
import { accountApi, callApi } from "./api";
import {
  cancelOutgoingCall,
  CALL_ACTION_PENDING_TIMEOUT_MS,
  declineIncomingCall,
  hangupCall,
  OUTGOING_SETUP_TIMEOUT_MS,
  reconcileOutgoingCallGuards,
  setCallHeld,
  setCallMuted,
  startOutgoingCall,
} from "./outgoingCall";

vi.mock("./api", () => ({
  accountApi: { register: vi.fn(), unregister: vi.fn() },
  settingsApi: { patch: vi.fn() },
  callApi: {
    make: vi.fn(),
    hangup: vi.fn(),
    mute: vi.fn(),
    hold: vi.fn(),
    setSpeakerMuted: vi.fn(),
    getActiveCalls: vi.fn(),
  },
}));

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/**
 * Models the watchdog boundary where the backend has settled and run finally,
 * while delivery to settleWithin is delayed until after its timer wins.
 */
function settledBeforeDeliveryRequest(outcome: "resolved" | "rejected") {
  let settleBackend: (() => void) | undefined;
  let runFinally: (() => void) | undefined;
  const guardedRequest = {
    then: () => Promise.resolve(),
  };
  const settlementStage = {
    finally: (handler: () => void) => {
      runFinally = handler;
      return guardedRequest;
    },
  };
  const backendRequest = {
    then: (
      onResolved: () => void,
      onRejected: (error: unknown) => void,
    ) => {
      settleBackend = () => {
        try {
          if (outcome === "resolved") onResolved();
          else onRejected(new Error("boundary rejection"));
        } catch {
          // The synthetic stage records rejection through the supplied handler.
        }
      };
      return settlementStage;
    },
  } as unknown as Promise<void>;

  return {
    promise: backendRequest,
    settle: () => {
      settleBackend?.();
      runFinally?.();
    },
  };
}
const account: Account = {
  ...accountFixture,
  id: "test-account",
  transport: "udp",
  srtp: "disabled",
  proxy: "",
  iceEnabled: false,
  stunServer: "",
  publishPresence: false,
  enabled: true,
  dialingPrefix: "",
} as Account;
const call = (state: ActiveCall["state"] = "connected", callId = 42): ActiveCall =>
  ({
    ...callFixture,
    callId,
    state,
    direction: "outgoing",
    accountId: account.id,
    isMuted: false,
    isOnHold: state === "onHold",
    connectedAt: state === "connected" ? "2026-01-01T00:00:00Z" : null,
  }) as ActiveCall;
const flush = async () => {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
};

describe("shared outgoing call coordinator", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.resetAllMocks();
    useCallStore.setState(useCallStore.getInitialState(), true);
    useAccountStore.setState({
      accounts: [account],
      selectedAccountId: account.id,
      registrationStatuses: { [account.id]: "registered" },
      switchingAccountIds: [],
    });
    vi.mocked(callApi.hangup).mockResolvedValue(undefined);
    vi.mocked(callApi.mute).mockResolvedValue(undefined);
    vi.mocked(callApi.hold).mockResolvedValue(undefined);
    vi.mocked(callApi.setSpeakerMuted).mockResolvedValue(undefined);
  });
  afterEach(() => {
    vi.clearAllTimers();
    vi.useRealTimers();
  });

  it("shares a synchronous guard across entrypoints and preserves edited dial input", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    expect(startOutgoingCall({ number: "1001" })).toEqual({ ok: true });
    expect(startOutgoingCall({ number: "1002" }).ok).toBe(false);
    useCallStore.getState().setDialInput("1003");
    expect(callApi.make).toHaveBeenCalledTimes(1);
    request.resolve(42);
    await flush();
    expect(useCallStore.getState().outgoingAttempt).toBeNull();
    expect(useCallStore.getState().activeCalls).toHaveLength(1);
    expect(useCallStore.getState().dialInput).toBe("1003");
  });

  it("keeps an early connected event when the ID is returned later", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    startOutgoingCall({ number: "1001" });
    useCallStore.getState().recordOutgoingCallEvent(42, "connected");
    request.resolve(42);
    await flush();
    expect(useCallStore.getState().activeCalls[0]).toMatchObject({
      callId: 42,
      state: "connected",
    });
    expect(useCallStore.getState().activeCalls[0].connectedAt).not.toBeNull();
  });

  it("does not downgrade connected evidence when an older setup event or snapshot arrives", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    startOutgoingCall({ number: "1001" });
    const snapshotRequest = {
      sequence: 1,
      startedRevision: useCallStore.getState().callRevision,
    };
    useCallStore.getState().recordOutgoingCallEvent(42, "connected");
    useCallStore.getState().recordOutgoingCallEvent(42, "dialing");
    useCallStore.getState().syncActiveCalls([call("dialing")], snapshotRequest, 0);
    request.resolve(42);
    await flush();
    expect(useCallStore.getState().activeCalls[0].state).toBe("connected");
  });

  it("does not associate another call's terminal event with the pending request", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    startOutgoingCall({ number: "1001" });
    useCallStore.getState().recordOutgoingCallEvent(41, "disconnected");
    request.resolve(42);
    await flush();
    expect(useCallStore.getState().activeCalls[0]).toMatchObject({ callId: 42, state: "dialing" });
  });

  it("retains terminal evidence beyond normal call removal and stale duplicate events", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    startOutgoingCall({ number: "1001" });
    useCallStore.getState().recordOutgoingCallEvent(42, "disconnected");
    useCallStore.getState().removeActiveCall(42);
    useCallStore.getState().recordOutgoingCallEvent(42, "dialing");
    request.resolve(42);
    await flush();
    expect(useCallStore.getState().activeCalls).toEqual([]);
    expect(useCallStore.getState().outgoingAttempt).toBeNull();
  });

  it("reuses the exact snapshot identity without overwriting connected state", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    startOutgoingCall({ number: "1001" });
    useCallStore.getState().recordOutgoingCallEvent(42, "dialing");
    useCallStore.getState().syncActiveCalls(
      [call()],
      {
        sequence: 1,
        startedRevision: useCallStore.getState().callRevision,
      },
      0,
    );
    request.resolve(42);
    await flush();
    expect(useCallStore.getState().activeCalls).toEqual([call()]);
  });

  it("carries cancellation intent across the late result and suppresses duplicate cancellation", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    startOutgoingCall({ number: "1001" });
    cancelOutgoingCall();
    cancelOutgoingCall();
    expect(callApi.hangup).not.toHaveBeenCalled();
    expect(useCallStore.getState().outgoingAttempt?.phase).toBe("cancelling");
    await vi.advanceTimersByTimeAsync(OUTGOING_SETUP_TIMEOUT_MS);
    expect(useCallStore.getState().outgoingAttempt?.cancellationSource).toBe("mainWindow");
    request.resolve(42);
    await flush();
    expect(callApi.hangup).toHaveBeenCalledTimes(1);
    expect(callApi.hangup).toHaveBeenCalledWith(42, undefined);
    expect(useCallStore.getState().outgoingAttempt).toBeNull();
  });

  it("does not hang up an already-ended late result", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    startOutgoingCall({ number: "1001" });
    cancelOutgoingCall();
    useCallStore.getState().recordOutgoingCallEvent(42, "disconnected");
    request.resolve(42);
    await flush();
    expect(callApi.hangup).not.toHaveBeenCalled();
    expect(useCallStore.getState().activeCalls).toEqual([]);
  });

  it("ends normal loading at the watchdog but keeps a guard until the service settles", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    startOutgoingCall({ number: "1001" });
    await vi.advanceTimersByTimeAsync(OUTGOING_SETUP_TIMEOUT_MS);
    expect(useCallStore.getState().outgoingAttempt?.phase).toBe("timedOut");
    expect(useCallStore.getState().callActionError).toContain("timed out");
    expect(startOutgoingCall({ number: "1002" }).ok).toBe(false);
    request.resolve(42);
    await flush();
    expect(callApi.hangup).toHaveBeenCalledTimes(1);
    expect(callApi.hangup).toHaveBeenCalledWith(42, "application");
  });

  it("clears rejected setup and exposes only a sanitized retry message", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    startOutgoingCall({ number: "1001" });
    request.reject(new Error("private backend details"));
    await flush();
    expect(useCallStore.getState().outgoingAttempt).toBeNull();
    expect(useCallStore.getState().callActionError).not.toContain("private");
    expect(startOutgoingCall({ number: "1002" }).ok).toBe(true);
    await flush();
  });

  it.each(["unregistered", "registering"] as const)(
    "requires explicit registration when %s",
    (status) => {
      useAccountStore.getState().updateRegistrationStatus(account.id, status);
      expect(startOutgoingCall({ number: "1001" })).toMatchObject({
        ok: false,
        error: expect.stringContaining("offline"),
      });
      expect(accountApi.register).not.toHaveBeenCalled();
      expect(callApi.make).not.toHaveBeenCalled();
    }
  );

  it("does not place a call while a previous account awaits confirmed unregistration", () => {
    useAccountStore.setState({ switchingAccountIds: ["previous-account"] });
    expect(startOutgoingCall({ number: "1001" })).toMatchObject({
      ok: false, error: expect.stringContaining("account switch"),
    });
    expect(callApi.make).not.toHaveBeenCalled();
  });

  it.each(["", "+", "+1#", "sip:1001@example.invalid", "1".repeat(65), "10\u00a001"])(
    "rejects invalid or oversized target %s",
    (number) => {
      expect(startOutgoingCall({ number }).ok).toBe(false);
      expect(callApi.make).not.toHaveBeenCalled();
    }
  );

  it("normalizes existing ASCII formatting but lets the backend apply the prefix once", async () => {
    useAccountStore.setState({ accounts: [{ ...account, dialingPrefix: "0" }] });
    vi.mocked(callApi.make).mockResolvedValue(42);
    expect(startOutgoingCall({ number: " +1 (202) 555-0104 " }).ok).toBe(true);
    expect(callApi.make).toHaveBeenCalledTimes(1);
    expect(callApi.make).toHaveBeenCalledWith("+12025550104", account.id, false);
    await flush();
  });

  it.each(["1".repeat(17), "++", "00"])(
    "preserves prefix and combined target bounds for %s",
    (prefix) => {
      useAccountStore.setState({ accounts: [{ ...account, dialingPrefix: prefix }] });
      expect(startOutgoingCall({ number: "1".repeat(64) }).ok).toBe(false);
      expect(callApi.make).not.toHaveBeenCalled();
    }
  );

  it("does not silently choose another account for an invalid explicit account", () => {
    expect(startOutgoingCall({ number: "1001", accountId: "missing" }).ok).toBe(false);
    expect(callApi.make).not.toHaveBeenCalled();
  });

  it("recovers overflow by exact-ID lookup and does not resurrect a dropped terminal call", async () => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([call("connected", 99)]);
    startOutgoingCall({ number: "1001" });
    for (let id = 1; id <= 65; id++)
      useCallStore.getState().recordOutgoingCallEvent(id, "disconnected");
    expect(Object.keys(useCallStore.getState().outgoingAttempt!.events)).toHaveLength(64);
    request.resolve(65);
    await flush();
    expect(useCallStore.getState().activeCalls).toEqual([]);
    expect(useCallStore.getState().outgoingAttempt).toBeNull();
    expect(callApi.hangup).not.toHaveBeenCalled();
  });

  it.each([false, true])("preserves the initiating source when buffer recovery ends a live call (manual cancel: %s)", async (manual) => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([call("connected", 80)]);
    startOutgoingCall({ number: "1001" });
    if (manual) cancelOutgoingCall();
    for (let id = 1; id <= 65; id++) useCallStore.getState().recordOutgoingCallEvent(id, "disconnected");
    request.resolve(80);
    await flush();
    expect(vi.mocked(callApi.hangup).mock.calls).toEqual([[80, manual ? undefined : "application"]]);
  });

  it.each([false, true])("allows a manual cancellation retry after failed overflow confirmation (still active: %s)", async live => {
    const request = deferred<number>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    vi.mocked(callApi.getActiveCalls)
      .mockRejectedValueOnce(new Error("unavailable"))
      .mockResolvedValueOnce(live ? [call("connected", 65)] : []);
    startOutgoingCall({ number: "1001" });
    for (let id = 1; id <= 65; id++)
      useCallStore.getState().recordOutgoingCallEvent(id, "disconnected");
    request.resolve(65);
    await flush();
    expect(useCallStore.getState().outgoingAttempt).toMatchObject({
      phase: "timedOut",
      resolvedCallId: 65,
    });
    expect(useCallStore.getState().activeCalls).toEqual([]);
    expect(callApi.hangup).not.toHaveBeenCalled();
    cancelOutgoingCall();
    await flush();
    expect(useCallStore.getState().outgoingAttempt).toBeNull();
    expect(vi.mocked(callApi.hangup).mock.calls).toEqual(live ? [[65, undefined]] : []);
  });

  it("retains terminal evidence received during an overflow recovery query", async () => {
    const request = deferred<number>();
    const snapshot = deferred<ActiveCall[]>();
    vi.mocked(callApi.make).mockReturnValue(request.promise);
    vi.mocked(callApi.getActiveCalls).mockReturnValue(snapshot.promise);
    startOutgoingCall({ number: "1001" });
    for (let id = 1; id <= 65; id++) useCallStore.getState().recordOutgoingCallEvent(id, "dialing");
    request.resolve(65);
    await flush();
    useCallStore.getState().recordOutgoingCallEvent(65, "disconnected");
    snapshot.resolve([call("connected", 65)]);
    await flush();
    expect(useCallStore.getState().activeCalls).toEqual([]);
    expect(callApi.hangup).not.toHaveBeenCalled();
  });

  it("shares hangup while IPC is pending but allows retry after a missing terminal event", async () => {
    const request = deferred<void>();
    vi.mocked(callApi.hangup).mockReturnValue(request.promise);
    useCallStore.getState().addActiveCall(call("dialing"));
    const first = hangupCall(42);
    void hangupCall(42);
    expect(callApi.hangup).toHaveBeenCalledTimes(1);
    request.resolve();
    await first;
    expect(useCallStore.getState().hangupPendingCallIds).toEqual([]);
    await hangupCall(42);
    expect(callApi.hangup).toHaveBeenCalledTimes(2);
  });

  it("releases a stale Decline once connected without affecting a new deliberate Hang up", async () => {
    const stale = deferred<void>();
    const deliberate = deferred<void>();
    vi.mocked(callApi.hangup).mockReturnValueOnce(stale.promise).mockReturnValueOnce(deliberate.promise);
    const ringing = { ...call("ringing"), direction: "incoming" as const };
    useCallStore.getState().addActiveCall(ringing);
    const first = declineIncomingCall(42);
    expect(callApi.hangup).toHaveBeenCalledWith(42, "decline");
    reconcileOutgoingCallGuards([{ ...ringing, state: "connecting" }]);
    expect(useCallStore.getState().hangupPendingCallIds).toEqual([42]);
    useCallStore.getState().updateCallState(42, "connected");
    reconcileOutgoingCallGuards(useCallStore.getState().activeCalls);
    expect(useCallStore.getState().hangupPendingCallIds).toEqual([]);
    await declineIncomingCall(42);
    const next = hangupCall(42);
    expect(vi.mocked(callApi.hangup).mock.calls).toEqual([[42, "decline"], [42, undefined]]);
    stale.reject(new Error("Incoming call is no longer ringing"));
    await first;
    expect(useCallStore.getState().hangupPendingCallIds).toEqual([42]);
    expect(useCallStore.getState().callActionError).toBeNull();
    deliberate.resolve();
    await next;
  });

  it("bounds visible hangup pending but retains the safety guard until IPC settles", async () => {
    const backend = deferred<void>();
    vi.mocked(callApi.hangup).mockReturnValueOnce(backend.promise);
    useCallStore.getState().addActiveCall(call("connected"));

    const first = hangupCall(42);
    await vi.advanceTimersByTimeAsync(CALL_ACTION_PENDING_TIMEOUT_MS);
    await first;
    expect(useCallStore.getState().hangupPendingCallIds).toEqual([]);
    expect(useCallStore.getState().hangupUnconfirmedCallIds).toEqual([42]);
    expect(useCallStore.getState().callActionError).toContain("still being confirmed");

    await hangupCall(42);
    expect(callApi.hangup).toHaveBeenCalledTimes(1);

    backend.resolve();
    await flush();
    expect(useCallStore.getState().hangupUnconfirmedCallIds).toEqual([]);
    await hangupCall(42);
    expect(callApi.hangup).toHaveBeenCalledTimes(2);
  });

  it("does not strand Hang up unconfirmed when settlement beats the timeout continuation", async () => {
    const boundary = settledBeforeDeliveryRequest("resolved");
    vi.mocked(callApi.hangup).mockReturnValueOnce(boundary.promise);
    useCallStore.getState().addActiveCall(call("connected"));

    const first = hangupCall(42);
    boundary.settle();
    await vi.advanceTimersByTimeAsync(CALL_ACTION_PENDING_TIMEOUT_MS);
    await first;

    expect(useCallStore.getState().hangupPendingCallIds).toEqual([]);
    expect(useCallStore.getState().hangupUnconfirmedCallIds).toEqual([]);
    expect(useCallStore.getState().callActionError).toBeNull();
    await hangupCall(42);
    expect(callApi.hangup).toHaveBeenCalledTimes(2);
  });

  it("does not issue mute/hold in setup or terminal states even through stale handlers", async () => {
    useCallStore.getState().addActiveCall(call("dialing"));
    await setCallMuted(42, true);
    await setCallHeld(42, true);
    useCallStore.getState().updateCallState(42, "disconnected");
    await setCallMuted(42, true);
    await setCallHeld(42, true);
    expect(callApi.mute).not.toHaveBeenCalled();
    expect(callApi.hold).not.toHaveBeenCalled();
  });

  it("does not resurrect or show stale errors when a pending hold fails after terminal", async () => {
    const request = deferred<void>();
    vi.mocked(callApi.hold).mockReturnValue(request.promise);
    useCallStore.getState().addActiveCall(call());
    const first = setCallHeld(42, true);
    void setCallHeld(42, true);
    expect(callApi.hold).toHaveBeenCalledTimes(1);
    useCallStore.getState().updateCallState(42, "disconnected");
    request.reject(new Error("failed"));
    await first;
    expect(useCallStore.getState().activeCalls[0].state).toBe("disconnected");
    expect(useCallStore.getState().callActionError).toBeNull();
  });

  it("keeps the confirmed hold state while pending and blocks duplicate IPC", async () => {
    const backend = deferred<void>();
    vi.mocked(callApi.hold).mockReturnValueOnce(backend.promise);
    useCallStore.getState().addActiveCall(call("connected"));

    const first = setCallHeld(42, true);
    await vi.advanceTimersByTimeAsync(CALL_ACTION_PENDING_TIMEOUT_MS);
    await first;
    expect(useCallStore.getState().callControlPending).toEqual({});
    expect(useCallStore.getState().callControlUnconfirmed).toEqual({ "42:hold": true });
    expect(useCallStore.getState().activeCalls[0]).toMatchObject({
      state: "connected",
      isOnHold: false,
    });

    await setCallHeld(42, false);
    expect(callApi.hold).toHaveBeenCalledTimes(1);

    backend.resolve();
    await flush();
    expect(useCallStore.getState().activeCalls[0]).toMatchObject({ state: "onHold", isOnHold: true });
    expect(useCallStore.getState().callControlUnconfirmed).toEqual({});
    await setCallHeld(42, false);
    expect(callApi.hold).toHaveBeenCalledTimes(2);
  });

  it("preserves confirmed state when rejection beats the timeout continuation", async () => {
    const boundary = settledBeforeDeliveryRequest("rejected");
    vi.mocked(callApi.hold).mockReturnValueOnce(boundary.promise);
    useCallStore.getState().addActiveCall(call("connected"));

    const first = setCallHeld(42, true);
    expect(useCallStore.getState().activeCalls[0]).toMatchObject({
      state: "connected",
      isOnHold: false,
    });
    boundary.settle();
    await vi.advanceTimersByTimeAsync(CALL_ACTION_PENDING_TIMEOUT_MS);
    await first;

    expect(useCallStore.getState().activeCalls[0]).toMatchObject({
      state: "connected",
      isOnHold: false,
    });
    expect(useCallStore.getState().callControlPending).toEqual({});
    expect(useCallStore.getState().callControlUnconfirmed).toEqual({});
    expect(useCallStore.getState().callActionError).toContain("Could not change");
    await setCallHeld(42, true);
    expect(callApi.hold).toHaveBeenCalledTimes(2);
  });

  it("releases a timed-out guard only when a snapshot proves its target", async () => {
    const firstBackend = deferred<void>();
    const secondBackend = deferred<void>();
    vi.mocked(callApi.hold)
      .mockReturnValueOnce(firstBackend.promise)
      .mockReturnValueOnce(secondBackend.promise);
    useCallStore.getState().addActiveCall(call("connected"));

    const first = setCallHeld(42, true);
    await vi.advanceTimersByTimeAsync(CALL_ACTION_PENDING_TIMEOUT_MS);
    await first;
    reconcileOutgoingCallGuards([call("connected")]);
    expect(useCallStore.getState().callControlUnconfirmed).toEqual({ "42:hold": true });

    reconcileOutgoingCallGuards([call("onHold")]);
    expect(useCallStore.getState().callControlUnconfirmed).toEqual({});
    const second = setCallHeld(42, false);
    expect(callApi.hold).toHaveBeenCalledTimes(2);
    firstBackend.resolve();
    await flush();
    expect(useCallStore.getState().callControlPending).toEqual({ "42:hold": true });
    expect(useCallStore.getState().activeCalls[0].isOnHold).toBe(false);
    secondBackend.resolve();
    await second;
  });
  it("shares mute across route changes and never overrides a terminal call with late completion", async () => {
    const request = deferred<void>();
    vi.mocked(callApi.mute).mockReturnValue(request.promise);
    useCallStore.getState().addActiveCall(call());
    const first = setCallMuted(42, true);
    await setCallMuted(42, false);
    expect(callApi.mute).toHaveBeenCalledTimes(1);
    useCallStore.getState().updateCallState(42, "disconnected");
    request.reject(new Error("failed"));
    await first;
    expect(useCallStore.getState().activeCalls[0].state).toBe("disconnected");
    expect(useCallStore.getState().callActionError).toBeNull();
    expect(useCallStore.getState().callControlPending).toEqual({});
  });
});
