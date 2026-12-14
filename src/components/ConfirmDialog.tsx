import { clsx } from "clsx";
import { AlertCircle } from "lucide-react";
import { useEffect, useId, useRef, type RefObject } from "react";
import { restoreDialogFocus } from "../utils/dialogFocus";

interface Props {
  isOpen: boolean;
  title?: string;
  message: string;
  confirmLabel?: string;
  cancelLabel?: string;
  onConfirm: () => void;
  onCancel: () => void;
  type?: "info" | "warning" | "danger";
  busy?: boolean;
  errorMessage?: string | null;
  returnFocusRef?: RefObject<HTMLElement>;
}

const FOCUSABLE_SELECTOR = [
  "button:not([disabled])",
  "[href]",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

export function ConfirmDialog({
  isOpen,
  title,
  message,
  confirmLabel = "Confirm",
  cancelLabel = "Cancel",
  onConfirm,
  onCancel,
  type = "warning",
  busy = false,
  errorMessage,
  returnFocusRef,
}: Props) {
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const cancelButtonRef = useRef<HTMLButtonElement | null>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const onCancelRef = useRef(onCancel);
  const busyRef = useRef(busy);
  const titleId = useId();
  const messageId = useId();
  onCancelRef.current = onCancel;
  busyRef.current = busy;

  useEffect(() => {
    if (!isOpen) return undefined;

    previousFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const fallbackFocus = returnFocusRef?.current ?? null;
    const focusFrame = window.requestAnimationFrame(() => {
      cancelButtonRef.current?.focus();
    });

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        if (!busyRef.current) {
          event.preventDefault();
          onCancelRef.current();
        }
        return;
      }
      if (event.key !== "Tab" || !dialogRef.current) return;

      const focusable = Array.from(
        dialogRef.current.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)
      );
      if (focusable.length === 0) {
        event.preventDefault();
        dialogRef.current.focus();
        return;
      }

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const activeElement =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
      if (!activeElement || !focusable.includes(activeElement)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
      } else if (event.shiftKey && activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleKeyDown);
    return () => {
      window.cancelAnimationFrame(focusFrame);
      document.removeEventListener("keydown", handleKeyDown);
      restoreDialogFocus(previousFocusRef.current, fallbackFocus);
    };
  }, [isOpen, returnFocusRef]);

  if (!isOpen) return null;

  const colors = {
    info: "text-primary-400 bg-primary-500/20 shadow-[0_0_20px_rgba(59,130,246,0.2)]",
    warning: "text-accent-400 bg-accent-500/20 shadow-[0_0_20px_rgba(232,184,48,0.2)]",
    danger: "text-danger-400 bg-danger-500/20 shadow-[0_0_20px_rgba(239,68,68,0.2)]",
  };

  const btnColors = {
    info: "bg-primary-600 hover:bg-primary-500 text-white shadow-[0_8px_20px_-4px_rgba(59,130,246,0.4)]",
    warning:
      "bg-accent-500 hover:bg-accent-400 text-surface-950 shadow-[0_8px_20px_-4px_rgba(232,184,48,0.4)]",
    danger:
      "bg-danger-600 hover:bg-danger-500 text-white shadow-[0_8px_20px_-4px_rgba(239,68,68,0.4)]",
  };

  return (
    <div className="fixed inset-0 z-[100] flex items-center justify-center px-4 animate-fade-in">
      {/* Backdrop */}
      <button
        type="button"
        aria-label="Cancel confirmation"
        tabIndex={-1}
        className="absolute inset-0 bg-surface-950/80 backdrop-blur-md"
        onClick={() => {
          if (!busy) onCancel();
        }}
        disabled={busy}
      />

      {/* Dialog content */}
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={title ? undefined : "Confirmation"}
        aria-labelledby={title ? titleId : undefined}
        aria-describedby={messageId}
        aria-busy={busy}
        tabIndex={-1}
        className="relative flex max-h-[calc(100dvh-2rem)] w-full max-w-[260px] flex-col bg-surface-900/90 backdrop-blur-2xl border border-white/10 rounded-[32px] shadow-[0_32px_64px_-16px_rgba(0,0,0,0.6)] overflow-hidden animate-slide-up"
      >
        <div className="flex max-h-[calc(100dvh-2rem)] min-h-0 flex-col items-center p-5">
          {/* Icon */}
          <div
            className={clsx(
              "w-11 h-11 shrink-0 rounded-2xl flex items-center justify-center mb-3.5 transition-all duration-500",
              colors[type]
            )}
          >
            <AlertCircle className="w-5 h-5" strokeWidth={2.2} />
          </div>

          {title && (
            <h3
              id={titleId}
              className="shrink-0 text-sm font-bold text-white mb-2 text-center tracking-tight"
            >
              {title}
            </h3>
          )}

          <div className="mb-5 min-h-0 w-full overflow-y-auto overscroll-contain px-2">
            <p
              id={messageId}
              className={`whitespace-pre-wrap break-words text-center text-[11px] font-medium leading-normal text-surface-400 [overflow-wrap:anywhere] ${errorMessage ? "mb-2" : ""}`}
            >
              {message}
            </p>
            {errorMessage && (
              <p
                role="alert"
                className="rounded-lg border border-danger-500/20 bg-danger-500/10 px-2.5 py-2 text-center text-[10px] leading-normal text-danger-300 [overflow-wrap:anywhere]"
              >
                {errorMessage}
              </p>
            )}
          </div>

          <div className="flex w-full shrink-0 gap-2">
            <button
              ref={cancelButtonRef}
              type="button"
              onClick={onCancel}
              disabled={busy}
              className="flex-1 py-2 rounded-xl bg-white/5 hover:bg-white/10 text-surface-300 text-[10px] font-bold uppercase tracking-wider transition-all active:scale-95 disabled:cursor-not-allowed disabled:opacity-50"
            >
              {cancelLabel}
            </button>
            <button
              type="button"
              onClick={onConfirm}
              disabled={busy}
              className={clsx(
                "flex-1 py-2 rounded-xl font-bold text-[10px] uppercase tracking-wider transition-all duration-300 active:scale-95 disabled:cursor-not-allowed disabled:opacity-50",
                btnColors[type]
              )}
            >
              {confirmLabel}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
