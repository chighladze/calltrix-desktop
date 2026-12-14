import { describe, expect, it } from "vitest";
import type { ActiveCall } from "../types";
import {
  DEFAULT_ANSWER_HOTKEY,
  answerHotkeyFromKeyboardEvent,
  findRingingIncomingCall,
  matchesAnswerHotkey,
  normalizeAnswerHotkey,
  type AnswerHotkeyKeyboardEvent,
} from "./answerHotkey";

function keyboardEvent(
  overrides: Partial<AnswerHotkeyKeyboardEvent> = {},
): AnswerHotkeyKeyboardEvent {
  return {
    key: "F2",
    repeat: false,
    isComposing: false,
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    ...overrides,
  };
}

function activeCall(overrides: Partial<ActiveCall>): ActiveCall {
  return {
    id: "call-1",
    callId: 1,
    remoteUri: "sip:100@example.test",
    remoteName: "Caller",
    remoteNumber: "100",
    direction: "incoming",
    state: "ringing",
    startedAt: null,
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

describe("answer hotkey", () => {
  it("normalizes supported function keys and falls back to F2", () => {
    expect(DEFAULT_ANSWER_HOTKEY).toBe("F2");
    expect(normalizeAnswerHotkey(" f7 ")).toBe("F7");
    expect(normalizeAnswerHotkey("f12")).toBe("F12");
    expect(normalizeAnswerHotkey("F0")).toBe(DEFAULT_ANSWER_HOTKEY);
    expect(normalizeAnswerHotkey("F13")).toBe(DEFAULT_ANSWER_HOTKEY);
    expect(normalizeAnswerHotkey("Enter")).toBe(DEFAULT_ANSWER_HOTKEY);
    expect(normalizeAnswerHotkey(undefined)).toBe(DEFAULT_ANSWER_HOTKEY);
  });

  it("extracts only unmodified F1 through F12 key presses", () => {
    expect(answerHotkeyFromKeyboardEvent(keyboardEvent({ key: "F1" }))).toBe(
      "F1",
    );
    expect(answerHotkeyFromKeyboardEvent(keyboardEvent({ key: "f12" }))).toBe(
      "F12",
    );
    expect(answerHotkeyFromKeyboardEvent(keyboardEvent({ key: "F13" }))).toBe(
      null,
    );
    expect(answerHotkeyFromKeyboardEvent(keyboardEvent({ key: "A" }))).toBe(
      null,
    );
  });

  it.each([
    { repeat: true },
    { isComposing: true },
    { altKey: true },
    { ctrlKey: true },
    { metaKey: true },
    { shiftKey: true },
  ])("rejects repeat, composition, and modified key presses: %o", (modifier) => {
    expect(answerHotkeyFromKeyboardEvent(keyboardEvent(modifier))).toBe(null);
  });

  it("matches the configured key and safely falls back for invalid settings", () => {
    expect(matchesAnswerHotkey(keyboardEvent({ key: "F7" }), " f7 ")).toBe(
      true,
    );
    expect(matchesAnswerHotkey(keyboardEvent({ key: "F2" }), "F7")).toBe(
      false,
    );
    expect(matchesAnswerHotkey(keyboardEvent({ key: "F2" }), "invalid")).toBe(
      true,
    );
    expect(
      matchesAnswerHotkey(keyboardEvent({ key: "F2", repeat: true }), "F2"),
    ).toBe(false);
  });
});

describe("findRingingIncomingCall", () => {
  it("returns the first incoming ringing call in store order", () => {
    const calls = [
      activeCall({ callId: 10, direction: "outgoing", state: "ringing" }),
      activeCall({ callId: 11, direction: "incoming", state: "connected" }),
      activeCall({ callId: 12, direction: "incoming", state: "ringing" }),
      activeCall({ callId: 13, direction: "incoming", state: "ringing" }),
    ];

    expect(findRingingIncomingCall(calls)?.callId).toBe(12);
  });

  it("returns null when there is no incoming ringing call", () => {
    const calls = [
      activeCall({ direction: "outgoing", state: "ringing" }),
      activeCall({ direction: "incoming", state: "connected" }),
    ];

    expect(findRingingIncomingCall(calls)).toBeNull();
  });
});
