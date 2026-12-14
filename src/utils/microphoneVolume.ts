export type MicrophoneVolumeTone =
  | "muted"
  | "low"
  | "recommended"
  | "high"
  | "maximum";

export const DEFAULT_MICROPHONE_VOLUME_PERCENT = 70;
export const DEFAULT_MICROPHONE_BOOST_ENABLED = false;

export function isRecommendedMicrophoneConfiguration(
  volumePercent: number,
  boostEnabled: boolean,
): boolean {
  return (
    volumePercent === DEFAULT_MICROPHONE_VOLUME_PERCENT &&
    boostEnabled === DEFAULT_MICROPHONE_BOOST_ENABLED
  );
}

export interface MicrophoneVolumeGuidance {
  value: number;
  effectivePercent: number;
  tone: MicrophoneVolumeTone;
  label: string;
  statusLabel: string;
  description: string;
  accentClassName: string;
  textClassName: string;
  badgeClassName: string;
  ariaValueText: string;
}

const MIC_BOOST_MULTIPLIER = 3;

const TONE_STYLES: Record<
  MicrophoneVolumeTone,
  Pick<
    MicrophoneVolumeGuidance,
    "accentClassName" | "textClassName" | "badgeClassName"
  >
> = {
  muted: {
    accentClassName: "accent-surface-500",
    textClassName: "text-surface-400",
    badgeClassName: "border-white/10 bg-white/5 text-surface-400",
  },
  low: {
    accentClassName: "accent-primary-500",
    textClassName: "text-primary-300",
    badgeClassName: "border-primary-500/20 bg-primary-500/10 text-primary-300",
  },
  recommended: {
    accentClassName: "accent-success-500",
    textClassName: "text-success-300",
    badgeClassName: "border-success-500/20 bg-success-500/10 text-success-300",
  },
  high: {
    accentClassName: "accent-warning-500",
    textClassName: "text-warning-300",
    badgeClassName: "border-warning-500/20 bg-warning-500/10 text-warning-300",
  },
  maximum: {
    accentClassName: "accent-danger-500",
    textClassName: "text-danger-300",
    badgeClassName: "border-danger-500/20 bg-danger-500/10 text-danger-300",
  },
};

function normalizeVolume(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(100, Math.max(0, Math.round(value)));
}

/**
 * Convert persisted volume settings to the integer percentage used by sliders.
 *
 * Current settings use a normalized scalar (normally 0..1; runtime accepts up
 * to 2). Older/imported settings above 2 may already be a 0..100 percentage,
 * which must not be multiplied again. The UI itself remains bounded to 100%.
 */
export function persistedVolumeToUiPercent(
  value: number | null | undefined,
  fallbackPercent = DEFAULT_MICROPHONE_VOLUME_PERCENT,
): number {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return normalizeVolume(fallbackPercent);
  }

  return normalizeVolume(value <= 2 ? value * 100 : value);
}

function classifyVolume(value: number, effectivePercent: number): MicrophoneVolumeTone {
  if (value === 0) return "muted";
  if (effectivePercent < 50) return "low";
  if (effectivePercent < 80) return "recommended";
  if (effectivePercent < 95) return "high";
  return "maximum";
}

const LABELS: Record<MicrophoneVolumeTone, string> = {
  muted: "Muted",
  low: "Low",
  recommended: "Recommended",
  high: "High",
  maximum: "Maximum",
};

const DESCRIPTIONS: Record<MicrophoneVolumeTone, string> = {
  muted: "Microphone volume is muted.",
  low: "Below the recommended starting range.",
  recommended: "Recommended starting range; confirm during speech in Call Quality.",
  high: "High software gain; check Uplink peak in Call Quality while speaking.",
  maximum: "Maximum software gain; reduce it if Uplink peak approaches 0 dBFS.",
};

/**
 * Presents microphone gain as a starting-point guide, not a clipping verdict.
 * The live post-gain dBFS/limiter diagnostics remain the authoritative signal.
 */
export function getMicrophoneVolumeGuidance(
  value: number,
  boostEnabled = false,
): MicrophoneVolumeGuidance {
  const normalizedValue = normalizeVolume(value);
  const multiplier = boostEnabled ? MIC_BOOST_MULTIPLIER : 1;
  const effectivePercent = normalizedValue * multiplier;
  const tone = classifyVolume(normalizedValue, effectivePercent);
  const label = LABELS[tone];
  const boostLabel = boostEnabled && normalizedValue > 0 ? " · Boost x3" : "";
  const boostDescription =
    boostEnabled && normalizedValue > 0
      ? ` Microphone Boost is active (${effectivePercent}% effective software gain).`
      : "";

  return {
    value: normalizedValue,
    effectivePercent,
    tone,
    label,
    statusLabel: `${label}${boostLabel}`,
    description: `${DESCRIPTIONS[tone]}${boostDescription}`,
    ...TONE_STYLES[tone],
    ariaValueText: `${normalizedValue} percent, ${label.toLowerCase()}${
      boostEnabled && normalizedValue > 0 ? ", microphone boost times three" : ""
    }`,
  };
}
