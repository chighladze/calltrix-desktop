import { clsx } from "clsx";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  AUDIO_VOLUME_STEP_PERCENT,
  getWheelAdjustedVolume,
  normalizeAudioVolumePercent,
} from "../utils/audioVolume";
import type { MicrophoneVolumeTone } from "../utils/microphoneVolume";

export type AudioVolumeRailTone = "speaker" | MicrophoneVolumeTone;

const VOLUME_LEVELS = Array.from(
  { length: 100 / AUDIO_VOLUME_STEP_PERCENT },
  (_, index) => (index + 1) * AUDIO_VOLUME_STEP_PERCENT,
);

const toneClasses: Record<
  AudioVolumeRailTone,
  { fill: string; value: string }
> = {
  speaker: {
    fill: "bg-primary-500/70",
    value: "text-primary-400",
  },
  recommended: {
    fill: "bg-success-500/70",
    value: "text-success-400",
  },
  high: {
    fill: "bg-warning-500/70",
    value: "text-warning-400",
  },
  maximum: {
    fill: "bg-danger-500/70",
    value: "text-danger-400",
  },
  muted: {
    fill: "bg-surface-500/65",
    value: "text-surface-400",
  },
  low: {
    fill: "bg-primary-500/60",
    value: "text-primary-400",
  },
};

interface AudioVolumeRailProps {
  orientation?: "horizontal" | "vertical";
  ariaLabel: string;
  ariaValueText?: string;
  disabled?: boolean;
  onChange: (value: number) => void;
  size?: "default" | "compact";
  title: string;
  tone: AudioVolumeRailTone;
  value: number;
}

export function AudioVolumeRail({
  orientation = "vertical",
  ariaLabel,
  ariaValueText,
  disabled = false,
  onChange,
  size = "default",
  title,
  tone,
  value,
}: AudioVolumeRailProps) {
  const normalizedValue = normalizeAudioVolumePercent(value);
  const styles = toneClasses[tone];
  const [isValueVisible, setIsValueVisible] = useState(false);
  const hideValueTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  const clearHideValueTimer = useCallback(() => {
    if (hideValueTimerRef.current !== null) {
      clearTimeout(hideValueTimerRef.current);
      hideValueTimerRef.current = null;
    }
  }, []);

  const beginInteraction = useCallback(() => {
    clearHideValueTimer();
    setIsValueVisible(true);
  }, [clearHideValueTimer]);

  const finishInteraction = useCallback(() => {
    clearHideValueTimer();
    setIsValueVisible(false);
  }, [clearHideValueTimer]);

  const showValueTemporarily = useCallback(() => {
    beginInteraction();
    hideValueTimerRef.current = setTimeout(() => {
      hideValueTimerRef.current = null;
      setIsValueVisible(false);
    }, 700);
  }, [beginInteraction]);

  useEffect(
    () => () => {
      clearHideValueTimer();
    },
    [clearHideValueTimer],
  );

  useEffect(() => {
    const input = inputRef.current;
    if (!input) {
      return;
    }

    const handleWheel = (event: WheelEvent) => {
      if (
        disabled ||
        document.activeElement !== input ||
        event.deltaY === 0
      ) {
        return;
      }

      event.preventDefault();
      const nextValue = getWheelAdjustedVolume(normalizedValue, event.deltaY);
      if (nextValue !== normalizedValue) {
        onChange(nextValue);
      }
      showValueTemporarily();
    };

    input.addEventListener("wheel", handleWheel, { passive: false });
    return () => input.removeEventListener("wheel", handleWheel);
  }, [disabled, normalizedValue, onChange, showValueTemporarily]);

  return (
    <div
      className={clsx(
        "group relative",
        orientation === "horizontal" ? "h-5 w-full min-w-0 flex-1" : size === "compact" ? "h-10 w-5" : "h-12 w-4",
        "shrink-0",
        disabled && "opacity-40",
      )}
      title={title}
    >
      <span
        aria-hidden="true"
        className={clsx(
          "pointer-events-none absolute -top-2.5 left-1/2 z-10 -translate-x-1/2 text-[8px] font-semibold leading-none tabular-nums transition-opacity duration-150",
          styles.value,
          isValueVisible ? "opacity-100" : "opacity-0",
        )}
      >
        {normalizedValue}
      </span>
      <div className="absolute inset-0">
        <div className={clsx(
          "pointer-events-none absolute flex gap-0.5 rounded-sm transition-shadow group-focus-within:ring-2 group-focus-within:ring-primary-400/35 group-focus-within:ring-offset-1 group-focus-within:ring-offset-surface-950",
          orientation === "horizontal"
            ? "inset-x-0 top-1/2 h-2 -translate-y-1/2 flex-row"
            : ["inset-y-0 left-1/2 w-2 -translate-x-1/2 flex-col-reverse", size === "compact" ? "h-10" : "h-12"],
        )}>
          {VOLUME_LEVELS.map((level) => {
            const active = normalizedValue >= level;
            return (
              <span
                key={level}
                data-active={active}
                data-volume-level={level}
                className={clsx(
                  "min-h-0 flex-1 rounded-[1px] border transition-colors duration-100",
                  active
                    ? ["border-white/10", styles.fill]
                    : "border-white/[0.06] bg-surface-800/80",
                )}
              />
            );
          })}
        </div>
        <input
          ref={inputRef}
          type="range"
          min={0}
          max={100}
          step={AUDIO_VOLUME_STEP_PERCENT}
          value={normalizedValue}
          disabled={disabled}
          onChange={(event) => {
            onChange(Number(event.target.value));
            showValueTemporarily();
          }}
          onPointerDown={beginInteraction}
          onFocus={beginInteraction}
          onPointerUp={showValueTemporarily}
          onPointerCancel={finishInteraction}
          onBlur={finishInteraction}
          aria-label={ariaLabel}
          aria-orientation={orientation}
          aria-valuetext={ariaValueText ?? `${normalizedValue} percent`}
          className="absolute inset-0 h-full w-full cursor-pointer opacity-0 disabled:cursor-not-allowed"
          style={orientation === "vertical" ? { writingMode: "vertical-lr", direction: "rtl" } : undefined}
        />
      </div>
    </div>
  );
}
