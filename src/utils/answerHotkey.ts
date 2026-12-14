import type { ActiveCall, AnswerHotkey } from "../types";

export const DEFAULT_ANSWER_HOTKEY: AnswerHotkey = "F2";

const FUNCTION_KEY_PATTERN = /^F(?:[1-9]|1[0-2])$/;

export interface AnswerHotkeyKeyboardEvent {
  key: string;
  repeat?: boolean;
  isComposing?: boolean;
  altKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
}

function isAnswerHotkey(value: string): value is AnswerHotkey {
  return FUNCTION_KEY_PATTERN.test(value);
}

function parseAnswerHotkey(value: unknown): AnswerHotkey | null {
  if (typeof value !== "string") return null;

  const normalized = value.trim().toUpperCase();
  return isAnswerHotkey(normalized) ? normalized : null;
}

export function normalizeAnswerHotkey(value: unknown): AnswerHotkey {
  return parseAnswerHotkey(value) ?? DEFAULT_ANSWER_HOTKEY;
}

export function answerHotkeyFromKeyboardEvent(
  event: AnswerHotkeyKeyboardEvent,
): AnswerHotkey | null {
  if (
    event.repeat ||
    event.isComposing ||
    event.altKey ||
    event.ctrlKey ||
    event.metaKey ||
    event.shiftKey
  ) {
    return null;
  }

  return parseAnswerHotkey(event.key);
}

export function matchesAnswerHotkey(
  event: AnswerHotkeyKeyboardEvent,
  configuredHotkey: unknown,
): boolean {
  return (
    answerHotkeyFromKeyboardEvent(event) ===
    normalizeAnswerHotkey(configuredHotkey)
  );
}

export function findRingingIncomingCall(
  calls: readonly ActiveCall[],
): ActiveCall | null {
  return (
    calls.find(
      (call) => call.direction === "incoming" && call.state === "ringing",
    ) ?? null
  );
}
