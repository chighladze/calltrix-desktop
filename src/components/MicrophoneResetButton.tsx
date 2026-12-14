import { clsx } from "clsx";
import { RotateCcw } from "lucide-react";

interface Props {
  isRecommended: boolean;
  onClick: () => void;
  disabled?: boolean;
  compact?: boolean;
  className?: string;
}

export function MicrophoneResetButton({
  isRecommended,
  onClick,
  disabled = false,
  compact = false,
  className,
}: Props) {
  const description = "Reset microphone volume to 70% and turn Microphone Boost off";
  const isDisabled = disabled || isRecommended;

  return (
    <button
      type="button"
      onClick={onClick}
      disabled={isDisabled}
      aria-label={description}
      title={description}
      className={clsx(
        "inline-flex items-center justify-center gap-1 rounded-lg border font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-success-500/50",
        compact ? "px-2 py-1 text-[9px]" : "px-2.5 py-1.5 text-[10px] sm:text-xs",
        isRecommended
          ? "cursor-default border-success-500/20 bg-success-500/10 text-success-300 opacity-70"
          : disabled
            ? "cursor-wait border-white/10 bg-white/5 text-surface-500 opacity-50"
          : "border-white/10 bg-white/5 text-surface-300 hover:border-success-500/30 hover:bg-success-500/10 hover:text-success-300",
        className,
      )}
    >
      <RotateCcw size={compact ? 10 : 12} aria-hidden="true" />
      <span>
        {isRecommended
          ? "Recommended set"
          : compact
            ? "Reset 70%"
            : "Reset to recommended"}
      </span>
    </button>
  );
}
