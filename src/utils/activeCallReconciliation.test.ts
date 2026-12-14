import { describe, expect, it } from "vitest";
import type { ActiveCall } from "../types";
import { reconcileActiveCallSnapshot } from "./activeCallReconciliation";

function call(overrides: Partial<ActiveCall> = {}): ActiveCall {
  return {
    id: "42",
    callId: 42,
    remoteUri: "sip:2002@example.test",
    remoteName: "Synthetic Caller",
    remoteNumber: "***2002",
    direction: "outgoing",
    state: "connected",
    startedAt: "2026-01-01T10:00:00Z",
    connectedAt: "2026-01-01T10:00:05Z",
    durationSecs: 10,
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

function reconcile(
  overrides: Partial<Parameters<typeof reconcileActiveCallSnapshot>[0]> = {},
) {
  return reconcileActiveCallSnapshot({
    currentCalls: [],
    snapshotCalls: [],
    currentRevision: 0,
    pendingControls: {},
    request: { sequence: 1, startedRevision: 0 },
    lastAppliedSequence: 0,
    ...overrides,
  });
}

describe("active call snapshot reconciliation", () => {
  it("treats a fresh empty snapshot as authoritative", () => {
    const result = reconcile({ currentCalls: [call()] });

    expect(result.applied).toBe(true);
    expect(result.activeCalls).toEqual([]);
    expect(result.removedCallIds).toEqual([42]);
  });

  it("recovers an active backend call from an idle frontend", () => {
    const backendCall = call({ durationSecs: 15 });
    const result = reconcile({ snapshotCalls: [backendCall] });

    expect(result.activeCalls).toEqual([backendCall]);
  });

  it("preserves existing call order and appends discoveries deterministically", () => {
    const currentSecond = call({ callId: 2, id: "2", remoteName: "Current second" });
    const currentFirst = call({ callId: 1, id: "1", remoteName: "Current first" });
    const result = reconcile({
      currentCalls: [currentSecond, currentFirst],
      snapshotCalls: [
        call({ callId: 4, id: "4", startedAt: "2026-01-01T10:02:00Z" }),
        call({ callId: 1, id: "1", remoteName: "Backend first" }),
        call({ callId: 3, id: "3", startedAt: "2026-01-01T10:01:00Z" }),
        call({ callId: 2, id: "2", remoteName: "Backend second" }),
      ],
    });

    expect(result.activeCalls.map((active) => active.callId)).toEqual([2, 1, 3, 4]);
    expect(result.activeCalls.slice(0, 2).map((active) => active.remoteName)).toEqual([
      "Backend second",
      "Backend first",
    ]);
  });

  it("rejects the whole response when an event or local mutation advances the epoch", () => {
    const current = call({ state: "connected" });
    const currentCalls = [current];
    const result = reconcile({
      currentCalls,
      snapshotCalls: [call({ state: "dialing", connectedAt: null })],
      currentRevision: 8,
      request: { sequence: 2, startedRevision: 7 },
      lastAppliedSequence: 1,
    });

    expect(result.applied).toBe(false);
    expect(result.activeCalls).toBe(currentCalls);
    expect(result.activeCalls).toEqual([current]);
    expect(result.lastAppliedSequence).toBe(1);
  });

  it("ignores a response older than the latest applied request", () => {
    const current = call({ durationSecs: 20 });
    const result = reconcile({
      currentCalls: [current],
      snapshotCalls: [call({ durationSecs: 5 })],
      request: { sequence: 3, startedRevision: 0 },
      lastAppliedSequence: 4,
    });

    expect(result.applied).toBe(false);
    expect(result.activeCalls).toEqual([current]);
    expect(result.lastAppliedSequence).toBe(4);
  });

  it("keeps only active optimistic controls over authoritative backend fields", () => {
    const current = call({
      state: "onHold",
      isOnHold: true,
      isMuted: true,
      durationSecs: 4,
      remoteName: "Old name",
    });
    const backend = call({
      state: "connected",
      isOnHold: false,
      isMuted: false,
      durationSecs: 25,
      remoteName: "Backend name",
    });
    const result = reconcile({
      currentCalls: [current],
      snapshotCalls: [backend],
      pendingControls: { "42:hold": true, "42:mute": true },
    });

    expect(result.activeCalls[0]).toMatchObject({
      state: "onHold",
      isOnHold: true,
      isMuted: true,
      durationSecs: 25,
      remoteName: "Backend name",
    });
  });

  it("uses all backend fields once optimistic controls settle", () => {
    const backend = call({ state: "connected", isMuted: false, durationSecs: 30 });
    const result = reconcile({
      currentCalls: [call({ state: "onHold", isMuted: true })],
      snapshotCalls: [backend, call({ callId: 99, state: "disconnected" })],
    });

    expect(result.activeCalls).toEqual([backend]);
  });
});
