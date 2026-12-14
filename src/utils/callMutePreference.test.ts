import { afterEach, describe, expect, it, vi } from "vitest";
import {
  clearCallSpeakerMute, clearPendingCallMute, getCallSpeakerMute, getPendingCallMute,
  getPreCallMute, setCallSpeakerMute, setPendingCallMute, setPreCallMute,
} from "./callMutePreference";

afterEach(() => vi.unstubAllGlobals());

describe("call mute storage failures", () => {
  it("retains local choices on failed writes and releases them on cleanup or a successful write", () => {
    const denied = () => { throw new Error("storage unavailable"); };
    const storage = { getItem: () => null, setItem: denied, removeItem: denied };
    vi.stubGlobal("window", { localStorage: storage });
    setPreCallMute(true);
    setPendingCallMute(77, true);
    setCallSpeakerMute(77, true);
    expect(getPreCallMute()).toBe(true);
    expect(getPendingCallMute(77)).toBe(true);
    expect(getCallSpeakerMute(77)).toBe(true);
    expect(getPendingCallMute(78)).toBe(false);
    clearPendingCallMute(77);
    clearCallSpeakerMute(77);
    expect(getPendingCallMute(77)).toBe(false);
    expect(getCallSpeakerMute(77)).toBe(false);

    Object.assign(storage, { getItem: denied });
    setPreCallMute(false);
    expect(getPreCallMute()).toBe(false);
    Object.assign(storage, { removeItem: vi.fn(), getItem: () => "1" });
    setPreCallMute(false);
    expect(storage.removeItem).toHaveBeenCalledWith("calltrix:pre-call-mute");
    // Another window can now change the saved setting again.
    expect(getPreCallMute()).toBe(true);
  });
});
