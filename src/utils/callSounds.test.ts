import { afterEach, describe, expect, it, vi } from "vitest";
import { dtmfFrequencies, startIncomingRing, startRingback, stopAllSounds, stopBusyTone, stopIncomingRing, stopRingback } from "./callSounds";

describe("local keypad feedback", () => {
  it("assigns the correct two tones to digits and rejects unknown input", () => {
    expect(dtmfFrequencies("1")).toEqual([697, 1209]);
    expect(dtmfFrequencies("5")).toEqual([770, 1336]);
    expect(dtmfFrequencies("#")).toEqual([941, 1477]);
    expect(dtmfFrequencies("12")).toBeNull();
  });
});

describe("shared loop ownership", () => {
  afterEach(() => { stopAllSounds(); vi.unstubAllGlobals(); });

  it("stops only the requested slot, including while file playback is starting", async () => {
    const audio: Array<{ pause: ReturnType<typeof vi.fn> }> = [];
    class FakeAudio {
      src: string;
      pause = vi.fn();
      constructor(src: string) { this.src = src; audio.push(this); }
      play() { return Promise.resolve(); }
    }
    vi.stubGlobal("Audio", FakeAudio);

    startIncomingRing();
    stopRingback();
    stopBusyTone();
    await Promise.resolve();
    expect(audio[0].pause).not.toHaveBeenCalled();

    startRingback();
    expect(audio[0].pause).toHaveBeenCalledOnce();
    stopIncomingRing();
    await Promise.resolve();
    expect(audio[1].pause).not.toHaveBeenCalled();

    stopAllSounds();
    expect(audio[1].pause).toHaveBeenCalledOnce();
  });
});
