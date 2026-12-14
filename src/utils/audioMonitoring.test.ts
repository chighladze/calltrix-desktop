import { describe, expect, it } from "vitest";

import {
  normalizeAudioActivityLevel,
  shouldStartStandaloneMicMonitor,
  smoothAudioActivityLevel,
} from "./audioMonitoring";

describe("audio meter microphone ownership", () => {
  it("uses standalone capture only for the idle microphone meter", () => {
    expect(shouldStartStandaloneMicMonitor("mic", false)).toBe(true);
    expect(shouldStartStandaloneMicMonitor("mic", true)).toBe(false);
  });

  it("never opens microphone capture for the speaker meter", () => {
    expect(shouldStartStandaloneMicMonitor("speaker", false)).toBe(false);
    expect(shouldStartStandaloneMicMonitor("speaker", true)).toBe(false);
  });
});

describe("audio activity visualization", () => {
  it("rejects invalid input, removes the noise floor, and bounds visual gain", () => {
    expect(normalizeAudioActivityLevel(Number.NaN)).toBe(0);
    expect(normalizeAudioActivityLevel(-1)).toBe(0);
    expect(normalizeAudioActivityLevel(0.004)).toBe(0);
    expect(normalizeAudioActivityLevel(0.2)).toBeCloseTo(0.6);
    expect(normalizeAudioActivityLevel(1)).toBe(1);
  });

  it("uses a quick attack and a slower release without leaving a visual residue", () => {
    const attack = smoothAudioActivityLevel(0, 0.2);
    const release = smoothAudioActivityLevel(attack, 0);

    expect(attack).toBeCloseTo(0.33);
    expect(release).toBeGreaterThan(0);
    expect(release).toBeLessThan(attack);
    expect(smoothAudioActivityLevel(0.005, 0)).toBe(0);
  });

  it("normalizes invalid previous values before smoothing", () => {
    expect(smoothAudioActivityLevel(Number.POSITIVE_INFINITY, 0.1)).toBeCloseTo(0.165);
  });
});
