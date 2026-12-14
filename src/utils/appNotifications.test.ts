import { describe, expect, it } from "vitest";
import type { StartupRecoveryNotice } from "../types";
import { appNotificationReducer as reduce, createAppNotificationState, getPendingIncomingAction, sortAppNotifications, MAX_RECENT_INCOMING_INCIDENTS, MAX_TRANSIENT_NOTIFICATIONS } from "./appNotifications";

const recovery: StartupRecoveryNotice = { kind: "settings", severity: "warning", message: "Settings were recovered.", action: "Review your settings." };
describe("application notification incidents", () => {
  it("exposes an unresolved action when its incoming card moves into the main window", () => {
    const pending = { callId: 7, action: "transfer", phase: "pending" } as const;
    const unconfirmed = { ...pending, phase: "unconfirmed" } as const;
    let state = reduce(createAppNotificationState(), { type: "incoming", update: pending });
    expect(getPendingIncomingAction(state, 7)).toEqual(pending);
    expect(getPendingIncomingAction(state, 8)).toBeUndefined();
    state = reduce(state, { type: "incoming", update: unconfirmed });
    expect(getPendingIncomingAction(state, 7)).toEqual(unconfirmed);
    state = reduce(state, { type: "incoming", update: { ...pending, phase: "failed", message: "Transfer failed." } });
    expect(getPendingIncomingAction(state, 7)).toBeUndefined();
  });

  it("keeps recovery IDs stable across duplicate, reordered and stale startup snapshots", () => {
    const other = { ...recovery, kind: "database", severity: "error" as const };
    let state = reduce(createAppNotificationState(), { type: "startup-loaded", notices: [recovery, other, recovery] });
    expect(state.items).toHaveLength(2);
    const ids = state.items.map(item => item.id);
    state = reduce(state, { type: "startup-loaded", notices: [other, recovery] });
    state = reduce(state, { type: "startup-loaded", notices: [] });
    expect(state.items.map(item => item.id)).toEqual(ids);
    state = reduce(state, { type: "dismiss", id: ids[0] });
    state = reduce(state, { type: "startup-loaded", notices: [recovery, other] });
    expect(state.items.map(item => item.id)).toEqual([ids[1]]);
    expect(state.items[0].message).toContain(other.action);
  });

  it("keeps simultaneous sources and orders incoming feedback before errors, warnings and info", () => {
    let state = reduce(createAppNotificationState(), { type: "startup-loaded", notices: [recovery, { ...recovery, kind: "accounts", severity: "info" }] });
    state = reduce(state, { type: "notes-start", token: 1 });
    state = reduce(state, { type: "notes-error", token: 1, message: "Could not open Notes." });
    state = reduce(state, { type: "incoming", update: { callId: 41, action: "answer", phase: "pending" } });
    expect(sortAppNotifications(state.items).map(item => item.tone)).toEqual(["pending", "error", "warning", "info"]);
    expect(state.items).toHaveLength(4);
  });

  it("updates one incoming incident without dismissing pending or unconfirmed work", () => {
    let state = reduce(createAppNotificationState(), { type: "incoming", update: { callId: 41, action: "answer", phase: "pending" } });
    const id = state.items[0].id;
    state = reduce(state, { type: "dismiss", id });
    expect(state.items[0].dismissible).toBe(false);
    state = reduce(state, { type: "incoming", update: { callId: 41, action: "answer", phase: "unconfirmed", message: "Still waiting" } });
    expect(state.items[0]).toMatchObject({ id, tone: "warning", dismissible: false });
    state = reduce(state, { type: "incoming", update: { callId: 41, action: "answer", phase: "pending" } });
    expect(state.items[0].tone).toBe("warning");
    state = reduce(state, { type: "incoming", update: { callId: 41, action: "answer", phase: "failed", message: "Could not answer." } });
    expect(state.items[0]).toMatchObject({ id, tone: "error", dismissible: true });
  });

  it("keeps a dismissed failure hidden until an explicit new attempt", () => {
    const failed = { callId: 41, action: "answer" as const, phase: "failed" as const, message: "Could not answer." };
    let state = reduce(createAppNotificationState(), { type: "incoming", update: failed });
    const id = state.items[0].id;
    state = reduce(state, { type: "dismiss", id });
    state = reduce(state, { type: "incoming", update: failed });
    state = reduce(state, { type: "incoming", update: { ...failed, phase: "unconfirmed" } });
    expect(state.items).toEqual([]);
    state = reduce(state, { type: "incoming", update: { ...failed, phase: "pending" } });
    expect(state.items[0].id).not.toBe(id);
    state = reduce(state, { type: "incoming", update: failed });
    expect(state.items[0].tone).toBe("error");
  });

  it("ignores late incoming broadcasts after completion without affecting another call", () => {
    let state = createAppNotificationState();
    for (const callId of [41, 42]) state = reduce(state, { type: "incoming", update: { callId, action: "answer", phase: "pending" } });
    state = reduce(state, { type: "incoming", update: { callId: 41, action: "answer", phase: "completed" } });
    for (const phase of ["pending", "unconfirmed", "failed"] as const) {
      state = reduce(state, { type: "incoming", update: { callId: 41, action: "answer", phase } });
    }
    expect(state.items).toHaveLength(1);
    expect(state.items[0].id).toBe(state.incoming["42:answer"].id);
  });

  it("gives a new Notes attempt a fresh ID while ignoring stale failures and dismissed duplicates", () => {
    let state = reduce(createAppNotificationState(), { type: "notes-start", token: 1 });
    state = reduce(state, { type: "notes-error", token: 1, message: "Could not open Notes." });
    const id = state.items[0].id;
    state = reduce(state, { type: "dismiss", id });
    state = reduce(state, { type: "notes-error", token: 1, message: "Could not open Notes." });
    expect(state.items).toEqual([]);
    state = reduce(state, { type: "notes-start", token: 2 });
    state = reduce(state, { type: "notes-error", token: 1, message: "Outdated failure" });
    expect(state.items).toEqual([]);
    state = reduce(state, { type: "notes-error", token: 2, message: "Could not open Notes." });
    expect(state.items[0].id).not.toBe(id);
    state = reduce(state, { type: "notes-resolved", token: 2 });
    state = reduce(state, { type: "notes-error", token: 2, message: "Late failure after native state event" });
    expect(state.items).toEqual([]);
  });

  it("uses opaque IDs and fixed labels while keeping recovery details local and complete", () => {
    const detail = "Synthetic local recovery detail " + "a".repeat(300);
    const state = reduce(createAppNotificationState(), { type: "startup-loaded", notices: [{ ...recovery, kind: "__proto__", message: detail }] });
    expect(state.items[0]).toMatchObject({ id: "notice-1", title: "Startup recovery" });
    expect(state.items[0].message).toContain(detail);
    expect(state.items[0].message).toContain(recovery.action);
  });

  it("shows unexpected runtime errors without exposing the original error payload", () => {
    const state = reduce(createAppNotificationState(), { type: "runtime-error", runtime: {
      phase: "unhandled_rejection", errorKind: "type_error", line: 12, column: 4,
    } });
    expect(state.items[0]).toMatchObject({ source: "runtime", tone: "error", title: "Application problem", dismissible: true });
    expect(state.items[0].message).toContain("unhandled_rejection/type_error");
    expect(state.items[0].message).not.toContain("12");
    expect(state.items[0].message).not.toContain("4");
  });

  it("bounds retired and failed incidents while preserving recovery and active confirmation", () => {
    let state = reduce(createAppNotificationState(), { type: "startup-loaded", notices: [recovery] });
    state = reduce(state, { type: "incoming", update: { callId: 1, action: "answer", phase: "unconfirmed" } });
    const activeId = state.items.find(item => item.source === "incoming-action")!.id;
    for (let callId = 2; callId <= 400; callId++) {
      state = reduce(state, { type: "incoming", update: { callId, action: "answer", phase: "failed" } });
      if (callId % 2 === 0) {
        const id = state.incoming[`${callId}:answer`].id;
        state = reduce(state, { type: "dismiss", id });
        state = reduce(state, { type: "incoming", update: { callId, action: "answer", phase: "completed" } });
      }
    }
    expect(Object.keys(state.incoming)).toHaveLength(MAX_RECENT_INCOMING_INCIDENTS + 1);
    expect(state.items.length).toBeLessThanOrEqual(MAX_TRANSIENT_NOTIFICATIONS + 2);
    expect(state.items.some(item => item.source === "startup-recovery")).toBe(true);
    expect(state.items.some(item => item.id === activeId)).toBe(true);
    expect(state.dismissed).toEqual([]);
    const before = state.items;
    for (const phase of ["pending", "failed", "completed"] as const) {
      state = reduce(state, { type: "incoming", update: { callId: 400, action: "answer", phase } });
    }
    expect(state.items).toEqual(before);
    state = reduce(state, { type: "incoming", update: { callId: 1, action: "answer", phase: "completed" } });
    expect(state.items.some(item => item.id === activeId)).toBe(false);
  });

  it("accepts an older ringing call's first action after newer incidents leave the cache", () => {
    let state = createAppNotificationState();
    for (let callId = 2; callId <= MAX_RECENT_INCOMING_INCIDENTS + 40; callId++) {
      state = reduce(state, { type: "incoming", update: { callId, action: "answer", phase: "completed" } });
    }
    state = reduce(state, { type: "incoming", update: { callId: 1, action: "answer", phase: "pending" } });
    expect(state.items).toHaveLength(1);
    expect(state.items[0]).toMatchObject({ source: "incoming-action", tone: "pending", title: "Answering incoming call…" });
  });

  it("accepts a new decline action on an older call after its answer failed", () => {
    let state = createAppNotificationState();
    for (let callId = 2; callId <= MAX_RECENT_INCOMING_INCIDENTS + 40; callId++) {
      state = reduce(state, { type: "incoming", update: { callId, action: "answer", phase: "completed" } });
    }
    state = reduce(state, { type: "incoming", update: { callId: 1, action: "answer", phase: "failed" } });
    const failedId = state.items[0].id;
    state = reduce(state, { type: "dismiss", id: failedId });
    state = reduce(state, { type: "incoming", update: { callId: 1, action: "decline", phase: "pending" } });
    state = reduce(state, { type: "incoming", update: { callId: 1, action: "answer", phase: "failed" } });
    expect(state.items).toHaveLength(1);
    expect(state.items[0]).toMatchObject({ tone: "pending", title: "Declining incoming call…" });
    expect(state.items[0].id).not.toBe(failedId);
  });
});
