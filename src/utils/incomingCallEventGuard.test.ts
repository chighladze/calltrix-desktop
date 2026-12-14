import { describe, expect, it } from "vitest";
import type { ActiveCall } from "../types";
import { shouldHandleIncomingCallEvent } from "./incomingCallEventGuard";

const existingCall = { callId: 42 } as ActiveCall;

describe("incoming call event guard", () => {
  it("rejects an existing call or popup and accepts a new call", () => {
    expect(shouldHandleIncomingCallEvent(42, [existingCall], false)).toBe(false);
    expect(shouldHandleIncomingCallEvent(42, [], true)).toBe(false);
    expect(shouldHandleIncomingCallEvent(42, [], false)).toBe(true);
  });
});
