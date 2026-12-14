import { describe, expect, it } from "vitest";
import {
  getIncomingCallActionStatusMessage,
  isIncomingCallActionUpdate,
  reduceIncomingCallActionUpdate,
} from "./incomingCallActionChannel";

describe("incoming call action channel", () => {
  it("accepts only bounded typed action updates", () => {
    expect(
      isIncomingCallActionUpdate({ callId: 42, action: "answer", phase: "pending" }),
    ).toBe(true);
    expect(
      isIncomingCallActionUpdate({
        callId: 42,
        action: "answer",
        phase: "failed",
        message: "Please try again.",
      }),
    ).toBe(true);
    expect(
      isIncomingCallActionUpdate({ callId: 0, action: "answer", phase: "pending" }),
    ).toBe(false);
    expect(
      isIncomingCallActionUpdate({ callId: 42, action: "hangup", phase: "pending" }),
    ).toBe(false);
    expect(
      isIncomingCallActionUpdate({ callId: 42, action: "answer", phase: "failed" }),
    ).toBe(false);
    expect(
      isIncomingCallActionUpdate({
        callId: 42,
        action: "answer",
        phase: "failed",
        message: "x".repeat(241),
      }),
    ).toBe(false);
  });

  it("reduces pending, failure, completion, and stale-call updates", () => {
    const pending = reduceIncomingCallActionUpdate(null, {
      callId: 42,
      action: "answer",
      phase: "pending",
    });
    expect(pending).toEqual({
      callId: 42,
      action: "answer",
      pending: true,
      unconfirmed: false,
      error: null,
    });
    expect(getIncomingCallActionStatusMessage(pending!)).toBe(
      "Answering incoming call...",
    );

    const unconfirmed = reduceIncomingCallActionUpdate(pending, {
      callId: 42,
      action: "answer",
      phase: "unconfirmed",
      message: "Answer result unconfirmed.",
    });
    expect(unconfirmed).toMatchObject({ pending: false, unconfirmed: true });
    expect(getIncomingCallActionStatusMessage(unconfirmed!)).toContain("unconfirmed");

    expect(
      reduceIncomingCallActionUpdate(pending, {
        callId: 43,
        action: "decline",
        phase: "completed",
      }),
    ).toEqual(pending);

    expect(
      reduceIncomingCallActionUpdate(pending, {
        callId: 42,
        action: "decline",
        phase: "completed",
      }),
    ).toEqual(pending);

    const transferPending = reduceIncomingCallActionUpdate(null, {
      callId: 42,
      action: "transfer",
      phase: "pending",
    });
    expect(
      reduceIncomingCallActionUpdate(transferPending, {
        callId: 42,
        action: "answer",
        phase: "completed",
      }),
    ).toEqual(transferPending);
    expect(
      reduceIncomingCallActionUpdate(transferPending, {
        callId: 42,
        action: "decline",
        phase: "completed",
      }),
    ).toEqual(transferPending);

    const failed = reduceIncomingCallActionUpdate(unconfirmed, {
      callId: 42,
      action: "answer",
      phase: "failed",
      message: "Could not answer the incoming call. Please try again.",
    });
    expect(failed?.pending).toBe(false);
    expect(getIncomingCallActionStatusMessage(failed!)).toContain("Could not answer");
    expect(
      reduceIncomingCallActionUpdate(failed, {
        callId: 42,
        action: "answer",
        phase: "completed",
      }),
    ).toBeNull();
  });
});
