export const AUDIO_VOLUME_STEP_PERCENT = 10;

export function normalizeAudioVolumePercent(value: number): number {
  if (!Number.isFinite(value)) {
    return 0;
  }
  return Math.min(100, Math.max(0, Math.round(value)));
}

export function getWheelAdjustedVolume(value: number, deltaY: number): number {
  const normalizedValue = normalizeAudioVolumePercent(value);
  if (!Number.isFinite(deltaY) || deltaY === 0) {
    return normalizedValue;
  }

  const currentStep = normalizedValue / AUDIO_VOLUME_STEP_PERCENT;
  const nextStep = deltaY < 0
    ? Math.floor(currentStep) + 1
    : Math.ceil(currentStep) - 1;

  return normalizeAudioVolumePercent(nextStep * AUDIO_VOLUME_STEP_PERCENT);
}
