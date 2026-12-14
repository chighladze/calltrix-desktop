import { AlertCircle, AlertTriangle, Info, Loader2, X } from "lucide-react";
import { useId, useLayoutEffect, useRef, useState } from "react";
import { sortAppNotifications, type AppNotificationItem, type AppNotificationTone } from "../utils/appNotifications";

interface Props {
  notifications: readonly AppNotificationItem[];
  onDismiss: (id: string) => void;
  onEmptyFocus: () => void;
}
const SOURCE_LABELS = {
  "startup-recovery": "Startup recovery", "incoming-action": "Incoming call", "notes-window": "Notes", "runtime": "Application",
} as const;
const TONE_CLASSES: Record<AppNotificationTone, string> = {
  error: "border-danger-500/30 bg-danger-500/10 text-danger-100",
  warning: "border-amber-300/25 bg-amber-400/10 text-amber-100",
  info: "border-cyan-400/25 bg-cyan-500/10 text-cyan-100",
  pending: "border-primary-500/30 bg-primary-500/10 text-primary-100",
};
function NotificationIcon({ tone }: { tone: AppNotificationTone }) {
  const Icon = tone === "error" ? AlertCircle : tone === "warning" ? AlertTriangle : tone === "pending" ? Loader2 : Info;
  return <Icon size={15} aria-hidden="true" className={`shrink-0 ${tone === "pending" ? "motion-safe:animate-spin" : ""}`} />;
}

/** One compact in-flow region; expanded details never cover call controls. */
export function AppNotificationRegion({ notifications, onDismiss, onEmptyFocus }: Props) {
  const sorted = sortAppNotifications(notifications);
  const first = sorted[0];
  const attentionKey = first ? `${first.id}:${first.tone}` : "";
  const [selection, setSelection] = useState<{ id: string; attentionKey: string } | null>(null);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const detailsButtonRef = useRef<HTMLButtonElement | null>(null);
  const focusedItemRef = useRef<string | null>(null);
  const detailsId = useId();
  const current = selection?.attentionKey === attentionKey
    ? sorted.find(item => item.id === selection.id) ?? first : first;
  useLayoutEffect(() => {
    const focused = focusedItemRef.current;
    if (focused === null) return;
    if (!first) {
      focusedItemRef.current = null;
      onEmptyFocus();
    } else if (focused !== "details" && !notifications.some(item => item.id === focused)) {
      focusedItemRef.current = "details";
      detailsButtonRef.current?.focus();
    }
  }, [notifications, first, onEmptyFocus]);
  if (!current) return null;

  const dismiss = (item: AppNotificationItem, keyboardTriggered: boolean) => {
    if (!item.dismissible) return;
    onDismiss(item.id);
    if (keyboardTriggered) {
      if (notifications.length > 1) {
        focusedItemRef.current = "details";
        detailsButtonRef.current?.focus();
      } else {
        focusedItemRef.current = null;
        onEmptyFocus();
      }
    }
  };
  const buttonClass = "shrink-0 rounded-md px-2 py-1 text-[11px] transition hover:bg-white/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80";

  return (
    <section
      aria-label="Application notifications"
      className={`mx-2 mt-1 shrink-0 min-w-0 overflow-hidden rounded-lg border ${TONE_CLASSES[current.tone]}`}
      onBlurCapture={event => {
        if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) focusedItemRef.current = null;
      }}
      onKeyDown={event => {
        if (event.key !== "Escape" || !detailsOpen) return;
        event.preventDefault();
        event.stopPropagation();
        setDetailsOpen(false);
        focusedItemRef.current = "details";
        detailsButtonRef.current?.focus();
      }}
    >
      <div className="flex h-10 min-w-0 items-center gap-1.5 px-2">
        <span className="sr-only" role={first.tone === "error" ? "alert" : "status"} aria-atomic="true">
          {first.title}. {notifications.length} {notifications.length === 1 ? "notification" : "notifications"}.
        </span>
        <NotificationIcon tone={current.tone} />
        <span className="min-w-0 flex-1 truncate text-[11px] font-medium">{current.title}</span>
        <span className="shrink-0 text-[10px] tabular-nums opacity-75" aria-label={`${notifications.length} notifications`}>
          {notifications.length}
        </span>
        <button ref={detailsButtonRef} type="button" className={buttonClass}
          onFocus={() => { focusedItemRef.current = "details"; }}
          aria-expanded={detailsOpen} aria-controls={detailsId}
          aria-label={detailsOpen ? "Hide notification details" : "Show notification details"}
          onClick={() => setDetailsOpen(open => !open)}>
          {detailsOpen ? "Hide" : "Details"}
        </button>
        {current.dismissible && <button type="button" className={buttonClass}
          onFocus={() => { focusedItemRef.current = current.id; }}
          aria-label="Dismiss selected notification" onClick={event => dismiss(current, event.detail === 0)}>
          <X size={14} aria-hidden="true" />
        </button>}
      </div>
      {detailsOpen && <div id={detailsId} className="max-h-36 overflow-y-auto overscroll-contain border-t border-white/10 p-2">
        <ul aria-label="Notification details" className="space-y-1.5">
          {sorted.map((item, index) => <li key={item.id} className="rounded-md bg-white/5 p-2 text-[11px]">
            <div className="flex items-start gap-1.5">
              <button type="button" aria-pressed={current.id === item.id}
                onFocus={() => { focusedItemRef.current = item.id; }}
                aria-label={`Select ${SOURCE_LABELS[item.source]} notification ${index + 1}`}
                className="min-w-0 flex-1 rounded text-left font-medium focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80"
                onClick={() => setSelection({ id: item.id, attentionKey })}>
                <span className="break-words [overflow-wrap:anywhere]">{item.title}</span>
              </button>
              {item.dismissible && <button type="button" className={buttonClass}
                onFocus={() => { focusedItemRef.current = item.id; }}
                aria-label={`Dismiss ${SOURCE_LABELS[item.source]} notification ${index + 1}`}
                onClick={event => dismiss(item, event.detail === 0)}><X size={13} aria-hidden="true" /></button>}
            </div>
            <p className="mt-1 break-words leading-snug opacity-85 [overflow-wrap:anywhere]">{item.message}</p>
            <span className="sr-only">{SOURCE_LABELS[item.source]}. {item.tone === "pending" ? "In progress" : item.tone}.</span>
          </li>)}
        </ul>
      </div>}
    </section>
  );
}
