import {
  Bell,
  CheckCircle2,
  CircleHelp,
  Database,
  NotebookPen,
  Pin,
  X,
} from "lucide-react";
import { useEffect, useId, useRef } from "react";

interface Props {
  isOpen: boolean;
  onClose: () => void;
}

const FOCUSABLE_SELECTOR = [
  "button:not([disabled])",
  "[href]",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

const HELP_SECTIONS = [
  {
    icon: NotebookPen,
    title: "Capture a follow-up",
    description:
      "Select New note, or start from a call or call-history entry to include its caller context.",
  },
  {
    icon: Bell,
    title: "Schedule a reminder",
    description:
      "Turn on Remind me and choose a local date and time. Due reminders appear as a yellow badge in Calltrix.",
  },
  {
    icon: CheckCircle2,
    title: "Review and complete",
    description:
      "Use search and the Open, Completed, and All filters. Mark finished follow-ups complete, or reopen them later.",
  },
  {
    icon: Pin,
    title: "Keep the window handy",
    description:
      "Pin keeps Notes above other windows for this session. Drag the title bar to move it; Calltrix remembers the position.",
  },
] as const;

export function NotesHelpDialog({ isOpen, onClose }: Props) {
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const closeButtonRef = useRef<HTMLButtonElement | null>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const onCloseRef = useRef(onClose);
  const titleId = useId();
  const descriptionId = useId();
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!isOpen) return undefined;

    previousFocusRef.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    const focusFrame = window.requestAnimationFrame(() => {
      closeButtonRef.current?.focus();
    });

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onCloseRef.current();
        return;
      }
      if (event.key !== "Tab" || !dialogRef.current) return;

      const focusable = Array.from(
        dialogRef.current.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR),
      );
      if (focusable.length === 0) {
        event.preventDefault();
        dialogRef.current.focus();
        return;
      }

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      } else if (!dialogRef.current.contains(document.activeElement)) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleKeyDown);
    return () => {
      window.cancelAnimationFrame(focusFrame);
      document.removeEventListener("keydown", handleKeyDown);
      const previousFocus = previousFocusRef.current;
      if (previousFocus?.isConnected) previousFocus.focus();
    };
  }, [isOpen]);

  if (!isOpen) return null;

  return (
    <div className="fixed inset-0 z-[90] flex items-center justify-center p-3 animate-fade-in">
      <button
        type="button"
        tabIndex={-1}
        aria-label="Close Notes help"
        className="absolute inset-0 bg-surface-950/80 backdrop-blur-md"
        onClick={onClose}
      />

      <div
        id="notes-help-dialog"
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={descriptionId}
        tabIndex={-1}
        className="relative flex max-h-[calc(100dvh-1.5rem)] w-full max-w-[400px] flex-col overflow-hidden rounded-2xl border border-white/10 bg-surface-900/98 shadow-[0_28px_70px_-24px_rgba(0,0,0,0.95)] animate-slide-up"
      >
        <header className="flex shrink-0 items-start gap-3 border-b border-white/5 px-4 py-3.5">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl border border-primary-400/25 bg-primary-500/15 text-primary-300 shadow-[0_0_18px_rgba(59,130,246,0.12)]">
            <CircleHelp className="h-[18px] w-[18px]" />
          </div>
          <div className="min-w-0 flex-1">
            <h2 id={titleId} className="text-sm font-semibold text-white">
              How Notes & reminders work
            </h2>
            <p
              id={descriptionId}
              className="mt-0.5 text-[10px] leading-relaxed text-surface-500"
            >
              A quick guide to capturing and completing follow-ups.
            </p>
          </div>
          <button
            ref={closeButtonRef}
            type="button"
            onClick={onClose}
            className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-surface-500 transition-colors hover:bg-white/10 hover:text-white focus:outline-none focus:ring-2 focus:ring-primary-400/60"
            aria-label="Close Notes help"
            title="Close"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </header>

        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 py-3">
          <div className="space-y-2">
            {HELP_SECTIONS.map((section, index) => {
              const Icon = section.icon;
              return (
                <section
                  key={section.title}
                  className="flex gap-3 rounded-xl border border-white/[0.07] bg-white/[0.035] px-3 py-2.5"
                >
                  <div className="relative flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-primary-500/10 text-primary-300">
                    <Icon className="h-3.5 w-3.5" />
                    <span className="absolute -left-1 -top-1 flex h-3.5 min-w-3.5 items-center justify-center rounded-full border border-surface-900 bg-surface-700 px-0.5 text-[7px] font-bold text-surface-200">
                      {index + 1}
                    </span>
                  </div>
                  <div className="min-w-0">
                    <h3 className="text-[11px] font-semibold text-surface-100">
                      {section.title}
                    </h3>
                    <p className="mt-0.5 text-[9.5px] leading-relaxed text-surface-400">
                      {section.description}
                    </p>
                  </div>
                </section>
              );
            })}
          </div>

          <div className="mt-3 flex gap-2.5 rounded-xl border border-primary-500/20 bg-primary-500/[0.07] px-3 py-2.5">
            <Database className="mt-0.5 h-4 w-4 shrink-0 text-primary-300" />
            <div>
              <h3 className="text-[10px] font-semibold text-primary-200">
                Stored locally
              </h3>
              <p className="mt-0.5 text-[9.5px] leading-relaxed text-surface-400">
                Notes are stored by Calltrix on this device and are not sent to
                the caller. Reminder notifications use generic text without
                note or caller details.
              </p>
            </div>
          </div>

          <p className="mt-3 text-center text-[9px] leading-relaxed text-surface-500">
            If Calltrix is closed when a reminder becomes due, it is checked at
            the next launch. System notifications depend on Calltrix and
            operating-system settings. Closing Notes asks before discarding an
            unsaved draft.
          </p>
        </div>

        <footer className="shrink-0 border-t border-white/5 bg-surface-950/35 px-4 py-3">
          <button
            type="button"
            onClick={onClose}
            className="flex h-8 w-full items-center justify-center rounded-xl border border-primary-400/35 bg-primary-500/15 text-[10px] font-semibold text-primary-200 transition-colors hover:bg-primary-500/25 focus:outline-none focus:ring-2 focus:ring-primary-400/60"
          >
            Got it
          </button>
        </footer>
      </div>
    </div>
  );
}
