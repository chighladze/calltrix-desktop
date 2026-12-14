import { describe, expect, it } from "vitest";

import {
  DEFAULT_MICROPHONE_BOOST_ENABLED,
  DEFAULT_MICROPHONE_VOLUME_PERCENT,
  getMicrophoneVolumeGuidance,
  isRecommendedMicrophoneConfiguration,
  persistedVolumeToUiPercent,
} from "./microphoneVolume";

describe("microphone volume guidance", () => {
  it("uses the recommended range for fresh frontend state", () => {
    expect(DEFAULT_MICROPHONE_VOLUME_PERCENT).toBe(70);
    expect(DEFAULT_MICROPHONE_BOOST_ENABLED).toBe(false);
    expect(getMicrophoneVolumeGuidance(DEFAULT_MICROPHONE_VOLUME_PERCENT).tone).toBe(
      "recommended",
    );
  });

  it("recognizes only the complete recommended reset state", () => {
    expect(isRecommendedMicrophoneConfiguration(70, false)).toBe(true);
    expect(isRecommendedMicrophoneConfiguration(69, false)).toBe(false);
    expect(isRecommendedMicrophoneConfiguration(70, true)).toBe(false);
  });

  it.each([
    [0, "muted"],
    [1, "low"],
    [49, "low"],
    [50, "recommended"],
    [70, "recommended"],
    [79, "recommended"],
    [80, "high"],
    [94, "high"],
    [95, "maximum"],
    [100, "maximum"],
  ] as const)("classifies %i%% as %s without boost", (value, tone) => {
    expect(getMicrophoneVolumeGuidance(value)).toMatchObject({ value, tone });
  });

  it("accounts for the backend's x3 microphone boost", () => {
    expect(getMicrophoneVolumeGuidance(20, true)).toMatchObject({
      tone: "recommended",
      effectivePercent: 60,
    });
    expect(getMicrophoneVolumeGuidance(70, true)).toMatchObject({
      tone: "maximum",
      effectivePercent: 210,
      statusLabel: "Maximum · Boost x3",
    });
    expect(getMicrophoneVolumeGuidance(0, true).tone).toBe("muted");
  });

  it("clamps invalid external values before presenting guidance", () => {
    expect(getMicrophoneVolumeGuidance(-10).value).toBe(0);
    expect(getMicrophoneVolumeGuidance(120).value).toBe(100);
    expect(getMicrophoneVolumeGuidance(Number.NaN).value).toBe(0);
  });

  it("converts normalized and legacy persisted volume values for the UI", () => {
    expect(persistedVolumeToUiPercent(0)).toBe(0);
    expect(persistedVolumeToUiPercent(0.7)).toBe(70);
    expect(persistedVolumeToUiPercent(1)).toBe(100);
    expect(persistedVolumeToUiPercent(1.5)).toBe(100);
    expect(persistedVolumeToUiPercent(2)).toBe(100);
    expect(persistedVolumeToUiPercent(20)).toBe(20);
    expect(persistedVolumeToUiPercent(70)).toBe(70);
    expect(persistedVolumeToUiPercent(100)).toBe(100);
  });

  it("bounds invalid persisted volume values and supports caller fallbacks", () => {
    expect(persistedVolumeToUiPercent(-1)).toBe(0);
    expect(persistedVolumeToUiPercent(120)).toBe(100);
    expect(persistedVolumeToUiPercent(Number.NaN)).toBe(70);
    expect(persistedVolumeToUiPercent(undefined, 100)).toBe(100);
  });

  it("provides visible and accessible non-color guidance", () => {
    const guidance = getMicrophoneVolumeGuidance(70);

    expect(guidance.statusLabel).toBe("Recommended");
    expect(guidance.accentClassName).toBe("accent-success-500");
    expect(guidance.ariaValueText).toBe("70 percent, recommended");
    expect(guidance.description).toContain("starting range");
  });
});
