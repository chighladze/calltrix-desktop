import { useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { restoreDialogFocus } from "../utils/dialogFocus";

const MODAL = '[aria-modal="true"][role="dialog"], [aria-modal="true"][role="alertdialog"], dialog[open]';
const HIDDEN = "[hidden], [inert], [aria-hidden='true']";
const FOCUSABLE = "button, input, select, textarea, a[href], [tabindex]";

function openModal(doc: Document): HTMLElement | undefined {
  const dialogs = Array.from(doc.querySelectorAll<HTMLElement>(MODAL)).reverse();
  const visible = dialogs.filter(dialog => !dialog.closest(HIDDEN) && dialog.getClientRects().length > 0);
  return visible.find(dialog => dialog.contains(doc.activeElement)) ?? visible[0];
}

// Portals follow React ancestry for keyboard events. A dialog whose Tab handler
// lives on its React element may never receive a keystroke from this region.
function keepTabInDialog(event: KeyboardEvent<HTMLElement>) {
  if (event.key !== "Tab" || event.defaultPrevented) return;
  const dialog = event.currentTarget.closest(MODAL);
  if (!dialog) return;
  const controls = Array.from(dialog.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(control =>
    control.tabIndex >= 0 && !control.matches(":disabled") && !control.closest(HIDDEN) && control.getClientRects().length > 0);
  const first = controls[0];
  const last = controls[controls.length - 1];
  const active = dialog.ownerDocument.activeElement;
  if (first && last && (event.shiftKey ? active === first : active === last)) {
    event.preventDefault();
    (event.shiftKey ? last : first).focus();
  }
}

/** Mount only while there are inline calls, so watching for a modal is scoped to ringing. */
export function IncomingCallsRegion({ children }: { children: ReactNode }) {
  const anchorRef = useRef<HTMLDivElement>(null);
  const [host] = useState(() => typeof document === "undefined" ? null : document.createElement("div"));

  useLayoutEffect(() => {
    const anchor = anchorRef.current;
    if (!anchor || !host) return;
    const doc = anchor.ownerDocument;
    let previous = doc.activeElement instanceof HTMLElement ? doc.activeElement : null;
    const place = () => {
      const parent = openModal(doc) ?? anchor;
      if (parent === host.parentElement) return;
      const focused = doc.activeElement;
      // Keep the emergency card visually separate from the dialer. Inside a
      // modal, stay within its own layout and keyboard focus boundary.
      host.className = parent === anchor
        ? "fixed inset-x-2 top-11 z-[70] mx-auto max-w-xs"
        : "contents";
      parent.appendChild(host);
      if (focused instanceof HTMLElement && host.contains(focused) && doc.activeElement !== focused) {
        focused.focus({ preventScroll: true });
      }
    };
    const trackFocus = (event: FocusEvent) => {
      if (event.target instanceof HTMLElement && !host.contains(event.target)) {
        previous = event.target;
        place();
      }
    };
    place();
    const observer = new MutationObserver(place);
    observer.observe(doc.body, { childList: true, subtree: true, attributes: true,
      attributeFilter: ["role", "aria-modal", "open", "hidden", "inert", "aria-hidden"] });
    doc.addEventListener("focusin", trackFocus);
    return () => {
      observer.disconnect();
      doc.removeEventListener("focusin", trackFocus);
      if (host.contains(doc.activeElement)) {
        const dialog = openModal(doc);
        restoreDialogFocus(dialog && !dialog.contains(previous) ? null : previous, dialog ?? null);
      }
      host.remove();
    };
  }, [host]);

  const region = <section aria-label="Incoming calls" onKeyDown={keepTabInDialog}
    className="max-h-[40vh] min-w-0 shrink-0 overflow-y-auto overscroll-contain rounded-2xl border border-primary-400/40 bg-surface-900 shadow-2xl">{children}</section>;

  if (!host) return region;
  return <><div ref={anchorRef} className="contents" />{createPortal(region, host)}</>;
}
