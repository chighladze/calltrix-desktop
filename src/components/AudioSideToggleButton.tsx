import { clsx } from "clsx";
import type { ReactNode } from "react";

type AudioToggleTone = "danger" | "warning";

const activeClasses: Record<AudioToggleTone, string> = {
  danger:
    "border-danger-500/60 bg-danger-500/15 text-danger-300 shadow-[0_0_0_1px_rgba(220,38,38,0.12),0_0_18px_rgba(220,38,38,0.22)] hover:bg-danger-500/25",
  warning:
    "border-warning-500/60 bg-warning-500/15 text-warning-200 shadow-[0_0_0_1px_rgba(234,179,8,0.12),0_0_18px_rgba(234,179,8,0.20)] hover:bg-warning-500/25",
};

interface AudioSideToggleButtonProps {
  active: boolean;
  disabled?: boolean;
  activeIcon: ReactNode;
  ariaLabel: string;
  ariaBusy?: boolean;
  inactiveIcon: ReactNode;
  onClick: () => void;
  size?: "default" | "compact";
  title?: string;
  tone: AudioToggleTone;
}

export function AudioSideToggleButton({
  active,
  disabled = false,
  activeIcon,
  ariaLabel,
  ariaBusy = false,
  inactiveIcon,
  onClick,
  size = "default",
  title,
  tone,
}: AudioSideToggleButtonProps) {
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      className={clsx(
        "shrink-0 rounded-xl border flex items-center justify-center backdrop-blur-md transition-all duration-300 active:scale-95 disabled:cursor-not-allowed disabled:opacity-40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80",
        size === "compact" ? "h-10 w-10" : "h-12 w-12",
        active
          ? activeClasses[tone]
          : "border-white/10 bg-white/5 text-surface-300 shadow-[0_0_0_1px_rgba(255,255,255,0.04),0_0_16px_rgba(255,255,255,0.05)] hover:bg-white/10 hover:text-white",
      )}
      aria-pressed={active}
      aria-label={ariaLabel}
      aria-busy={ariaBusy}
      title={title}
    >
      {active ? activeIcon : inactiveIcon}
    </button>
  );
}
