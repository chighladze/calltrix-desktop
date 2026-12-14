import { useEffect, useRef } from "react";
import {
  createBackspaceRepeatController,
  type BackspaceRepeatController,
} from "../utils/backspaceRepeat";

interface Props {
  onBackspace: () => void;
}

export function DialInputBackspaceButton({ onBackspace }: Props) {
  const onBackspaceRef = useRef(onBackspace);
  const repeatControllerRef = useRef<BackspaceRepeatController | null>(null);
  onBackspaceRef.current = onBackspace;

  if (repeatControllerRef.current === null) {
    repeatControllerRef.current = createBackspaceRepeatController(() => {
      onBackspaceRef.current();
    });
  }

  useEffect(
    () => () => {
      repeatControllerRef.current?.dispose();
    },
    [],
  );

  const repeatController = repeatControllerRef.current;

  return (
    <button
      type="button"
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        repeatController.pressStart();
      }}
      onPointerUp={() => repeatController.pressEnd()}
      onPointerCancel={() => repeatController.pressEnd()}
      onLostPointerCapture={() => repeatController.pressEnd()}
      onClick={() => repeatController.click()}
      aria-label="Delete last digit"
      title="Delete last digit"
      className="group absolute inset-y-px right-px z-20 flex w-10 items-center justify-center
                 rounded-r-[15px] border-l border-white/5 bg-transparent text-surface-500
                 transition-colors duration-150 hover:bg-white/[0.04] hover:text-surface-200
                 active:bg-primary-500/10 active:text-primary-200"
    >
      <BackspaceIcon
        className="h-[17px] w-[17px] transition-transform duration-150
                   group-active:-translate-x-0.5 group-active:scale-95"
      />
    </button>
  );
}

function BackspaceIcon({ className }: { className?: string }) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
    >
      <path d="M20 5.75H9.7a2 2 0 0 0-1.48.65L3.5 11.58a.63.63 0 0 0 0 .84l4.72 5.18a2 2 0 0 0 1.48.65H20a1.5 1.5 0 0 0 1.5-1.5v-9.5A1.5 1.5 0 0 0 20 5.75Z" />
      <path d="m12.25 9.25 5.5 5.5m0-5.5-5.5 5.5" />
    </svg>
  );
}
