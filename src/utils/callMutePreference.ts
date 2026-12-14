const PRE_CALL_MUTE_KEY = "calltrix:pre-call-mute";
const PENDING_CALL_MUTE_PREFIX = "calltrix:pending-call-mute:";
const PRE_CALL_SPEAKER_MUTE_KEY = "calltrix:pre-call-speaker-mute";
const CALL_SPEAKER_MUTE_PREFIX = "calltrix:call-speaker-mute:";
const LEGACY_PENDING_CALL_SPEAKER_MUTE_PREFIX = "calltrix:pending-call-speaker-mute:";

// A webview can lose storage access even while a call is ringing. Preserve
// explicit choices in this window if a write fails, until saved or cleared.
const unsavedFlags = new Map<string, boolean>();

function pendingCallMuteKey(callId: number): string {
  return `${PENDING_CALL_MUTE_PREFIX}${callId}`;
}

function callSpeakerMuteKey(callId: number): string {
  return `${CALL_SPEAKER_MUTE_PREFIX}${callId}`;
}

function legacyPendingCallSpeakerMuteKey(callId: number): string {
  return `${LEGACY_PENDING_CALL_SPEAKER_MUTE_PREFIX}${callId}`;
}

function getStoredFlag(key: string): boolean {
  if (typeof window === "undefined") return false;
  const unsaved = unsavedFlags.get(key);
  if (unsaved !== undefined) return unsaved;
  try {
    return window.localStorage?.getItem(key) === "1";
  } catch {
    // An unreadable microphone preference is not consent to transmit.
    return key === PRE_CALL_MUTE_KEY;
  }
}

function setStoredFlag(key: string, enabled: boolean) {
  if (typeof window === "undefined") return;
  try {
    const storage = window.localStorage;
    if (!storage) return;
    if (enabled) {
      storage.setItem(key, "1");
    } else {
      storage.removeItem(key);
    }
    unsavedFlags.delete(key);
  } catch {
    unsavedFlags.set(key, enabled);
  }
}

function clearStoredFlag(key: string) {
  unsavedFlags.delete(key);
  if (typeof window === "undefined") return;
  try {
    window.localStorage?.removeItem(key);
  } catch {
    // Storage failures must not interrupt call teardown.
  }
}

export function getPreCallMute(): boolean {
  return getStoredFlag(PRE_CALL_MUTE_KEY);
}

export function setPreCallMute(muted: boolean) {
  setStoredFlag(PRE_CALL_MUTE_KEY, muted);
}

export function getPendingCallMute(callId: number): boolean {
  return getStoredFlag(pendingCallMuteKey(callId));
}

export function setPendingCallMute(callId: number, muted: boolean) {
  setStoredFlag(pendingCallMuteKey(callId), muted);
}

export function clearPendingCallMute(callId: number) {
  clearStoredFlag(pendingCallMuteKey(callId));
}

export function getPreCallSpeakerMute(): boolean {
  return getStoredFlag(PRE_CALL_SPEAKER_MUTE_KEY);
}

export function setPreCallSpeakerMute(muted: boolean) {
  setStoredFlag(PRE_CALL_SPEAKER_MUTE_KEY, muted);
}

export function getCallSpeakerMute(callId: number): boolean {
  return (
    getStoredFlag(callSpeakerMuteKey(callId)) ||
    getStoredFlag(legacyPendingCallSpeakerMuteKey(callId))
  );
}

export function setCallSpeakerMute(callId: number, muted: boolean) {
  setStoredFlag(callSpeakerMuteKey(callId), muted);
  clearStoredFlag(legacyPendingCallSpeakerMuteKey(callId));
}

export function clearCallSpeakerMute(callId: number) {
  clearStoredFlag(callSpeakerMuteKey(callId));
  clearStoredFlag(legacyPendingCallSpeakerMuteKey(callId));
}
