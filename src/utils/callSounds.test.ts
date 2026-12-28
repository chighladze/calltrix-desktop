import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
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

  it("bundles the full incoming ringtone in place of the short synthetic loop", () => {
    const ringtone = readFileSync(new URL("../../public/sounds/incoming.mp3", import.meta.url));
    expect(createHash("sha256").update(ringtone).digest("hex")).toBe(
      "0524a844a36776a7912ceacc0888dbc80fafd58d23e837cd7c662d2902bfcd0d",
    );
  });

  it.each([
    [undefined, 1],
    [0, 0],
    [0.35, 0.35],
    [60, 0.6],
  ])("loops the incoming MP3 at the saved ring level %s", async (setting, expected) => {
    const audio = { play: vi.fn().mockResolvedValue(undefined), pause: vi.fn() };
    const Audio = vi.fn(function () { return audio; });
    vi.stubGlobal("Audio", Audio);

    startIncomingRing(setting);
    await Promise.resolve();

    expect(Audio).toHaveBeenCalledWith("/sounds/incoming.mp3");
    expect(audio).toMatchObject({ loop: true, volume: expected });
    expect(audio.play).toHaveBeenCalledOnce();
    stopIncomingRing();
    expect(audio.pause).toHaveBeenCalledOnce();
    expect(audio).toMatchObject({ currentTime: 0, src: "" });
  });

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
