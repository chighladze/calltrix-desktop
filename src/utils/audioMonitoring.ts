export type AudioMeterType = "mic" | "speaker";

const AUDIO_ACTIVITY_VISUAL_GAIN = 3;
const AUDIO_ACTIVITY_NOISE_FLOOR = 0.015;
const AUDIO_ACTIVITY_SETTLED_FLOOR = 0.01;

export function normalizeAudioActivityLevel(rawLevel: number): number {
  if (!Number.isFinite(rawLevel) || rawLevel <= 0) {
    return 0;
  }

  const normalized = Math.min(rawLevel * AUDIO_ACTIVITY_VISUAL_GAIN, 1);
  return normalized < AUDIO_ACTIVITY_NOISE_FLOOR ? 0 : normalized;
}

export function smoothAudioActivityLevel(
  previousLevel: number,
  rawLevel: number,
): number {
  const previous = Number.isFinite(previousLevel)
    ? Math.min(Math.max(previousLevel, 0), 1)
    : 0;
  const target = normalizeAudioActivityLevel(rawLevel);
  const smoothing = target > previous ? 0.55 : 0.18;
  const next = previous + (target - previous) * smoothing;

  if (target === 0 && next < AUDIO_ACTIVITY_SETTLED_FLOOR) {
    return 0;
  }
  return Math.min(Math.max(next, 0), 1);
}

export function shouldStartStandaloneMicMonitor(
  type: AudioMeterType,
  hasCallMediaOwnership: boolean,
): boolean {
  return type === "mic" && !hasCallMediaOwnership;
}
