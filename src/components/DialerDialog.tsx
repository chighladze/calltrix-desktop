import { X } from "lucide-react";
import { useEffect, useId, useRef, type ReactNode, type RefObject } from "react";
import { restoreDialogFocus } from "../utils/dialogFocus";

interface Props {
  title: string;
  onClose: () => void;
  children: ReactNode;
  returnFocusRef?: RefObject<HTMLElement | null>;
  maxWidthClass?: string;
  role?: "dialog" | "alertdialog";
  descriptionId?: string;
}

const FOCUSABLE_SELECTOR = [
  "button:not([disabled])",
  "input:not([disabled]):not([type='hidden'])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "a[href]",
  "[tabindex]:not([tabindex='-1'])",
].join(",");

function focusableControls(dialog: HTMLDivElement): HTMLElement[] {
  return Array.from(dialog.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
    control => control.tabIndex >= 0 && !control.matches(":disabled") &&
      !control.closest("[hidden], [inert], [aria-hidden='true']") &&
      control.getClientRects().length > 0,
  );
}

/** Mount only while open, so closed controls never remain in the tab order. */
export function DialerDialog({ title, onClose, children, returnFocusRef, maxWidthClass = "max-w-[320px]", role = "dialog", descriptionId }: Props) {
  const titleId = useId();
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const onCloseRef = useRef(onClose);
  const returnFocusRefRef = useRef(returnFocusRef);
  onCloseRef.current = onClose;
  returnFocusRefRef.current = returnFocusRef;

  useEffect(() => {
    if (typeof document === "undefined") return;
    const dialog = dialogRef.current;
    if (!dialog) return;
    const previous = typeof HTMLElement !== "undefined" && document.activeElement instanceof HTMLElement
      ? document.activeElement : null;
    const controls = focusableControls(dialog);
    const initial = controls.find(control => control.dataset.dialogInitialFocus === "true");
    (initial ?? controls[0] ?? dialog).focus();

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onCloseRef.current();
        return;
      }
      if (event.key !== "Tab") return;
      const controls = focusableControls(dialog);
      const first = controls[0];
      const last = controls[controls.length - 1];
      if (!first || !last) {
        event.preventDefault();
        dialog.focus();
      } else if (!controls.includes(document.activeElement as HTMLElement)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
      } else if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", handleKeyDown, true);
    return () => {
      document.removeEventListener("keydown", handleKeyDown, true);
      restoreDialogFocus(previous, returnFocusRefRef.current?.current ?? null);
    };
  }, []);

  return (
    <div className="fixed inset-0 z-[95] flex items-center justify-center p-3">
      <div className="absolute inset-0 bg-surface-950/80 backdrop-blur-sm" aria-hidden="true" onClick={() => onCloseRef.current()} />
      <div ref={dialogRef} role={role} aria-modal="true" aria-labelledby={titleId} aria-describedby={descriptionId} tabIndex={-1}
        className={`relative flex max-h-[calc(100dvh-24px)] w-full min-w-0 flex-col overflow-hidden rounded-2xl border border-white/10 bg-surface-900 shadow-2xl outline-none ${maxWidthClass}`}>
        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-white/10 px-3 py-2">
          <h2 id={titleId} className="min-w-0 break-words text-sm font-semibold text-white">{title}</h2>
          <button type="button" aria-label={`Close ${title}`} onClick={() => onCloseRef.current()}
            className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-surface-300 transition hover:bg-white/10 hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80">
            <X size={16} aria-hidden="true" />
          </button>
        </div>
        <div className="min-h-0 overflow-y-auto overscroll-contain p-3">{children}</div>
      </div>
    </div>
  );
}
