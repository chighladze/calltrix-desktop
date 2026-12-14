import { MoreHorizontal } from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";

export interface RowActionItem {
  id: string;
  label: string;
  onSelect: () => void | Promise<void>;
  icon: ReactNode;
  ariaLabel?: string;
  danger?: boolean;
  disabled?: boolean;
  separator?: boolean;
}

interface RowActionMenuProps {
  label: string;
  items: RowActionItem[];
}

const VIEWPORT_GUTTER = 8;
const MENU_GAP = 6;

export function RowActionMenu({ label, items }: RowActionMenuProps) {
  const [open, setOpen] = useState(false);
  const [position, setPosition] = useState({ left: 0, top: 0, ready: false });
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const itemRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const menuId = useId();

  const closeMenu = useCallback((restoreFocus = false) => {
    setOpen(false);
    if (restoreFocus) {
      triggerRef.current?.focus();
    }
  }, []);

  const updatePosition = useCallback(() => {
    if (!triggerRef.current || !menuRef.current) return;

    const triggerRect = triggerRef.current.getBoundingClientRect();
    const menuRect = menuRef.current.getBoundingClientRect();
    const maxLeft = Math.max(
      VIEWPORT_GUTTER,
      window.innerWidth - menuRect.width - VIEWPORT_GUTTER,
    );
    const left = Math.min(
      Math.max(VIEWPORT_GUTTER, triggerRect.right - menuRect.width),
      maxLeft,
    );
    const spaceBelow = window.innerHeight - triggerRect.bottom - VIEWPORT_GUTTER;
    const preferredTop =
      spaceBelow >= menuRect.height + MENU_GAP
        ? triggerRect.bottom + MENU_GAP
        : triggerRect.top - menuRect.height - MENU_GAP;
    const maxTop = Math.max(
      VIEWPORT_GUTTER,
      window.innerHeight - menuRect.height - VIEWPORT_GUTTER,
    );
    const top = Math.min(Math.max(VIEWPORT_GUTTER, preferredTop), maxTop);

    setPosition({ left, top, ready: true });
  }, []);

  useLayoutEffect(() => {
    if (!open) {
      setPosition((current) => ({ ...current, ready: false }));
      return;
    }

    updatePosition();
    const focusFrame = window.requestAnimationFrame(() => {
      const firstEnabled = itemRefs.current.find((item) => item && !item.disabled);
      firstEnabled?.focus();
    });

    return () => window.cancelAnimationFrame(focusFrame);
  }, [open, items.length, updatePosition]);

  useEffect(() => {
    if (!open) return undefined;

    const handlePointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (menuRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      closeMenu();
    };
    const handleWindowBlur = () => closeMenu(true);
    const handleViewportChange = () => closeMenu(true);

    document.addEventListener("pointerdown", handlePointerDown, true);
    window.addEventListener("blur", handleWindowBlur);
    window.addEventListener("resize", handleViewportChange);
    window.addEventListener("scroll", handleViewportChange, true);
    return () => {
      document.removeEventListener("pointerdown", handlePointerDown, true);
      window.removeEventListener("blur", handleWindowBlur);
      window.removeEventListener("resize", handleViewportChange);
      window.removeEventListener("scroll", handleViewportChange, true);
    };
  }, [closeMenu, open]);

  function enabledItemIndexes() {
    return items
      .map((item, index) => (item.disabled ? -1 : index))
      .filter((index) => index >= 0);
  }

  function handleMenuKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape") {
      event.preventDefault();
      closeMenu(true);
      return;
    }
    if (event.key === "Tab") {
      triggerRef.current?.focus();
      setOpen(false);
      return;
    }

    const enabledIndexes = enabledItemIndexes();
    if (enabledIndexes.length === 0) return;
    const activeIndex = itemRefs.current.findIndex(
      (item) => item === document.activeElement,
    );

    let nextIndex: number | null = null;
    if (event.key === "Home") {
      nextIndex = enabledIndexes[0];
    } else if (event.key === "End") {
      nextIndex = enabledIndexes[enabledIndexes.length - 1];
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const currentPosition = enabledIndexes.indexOf(activeIndex);
      const step = event.key === "ArrowDown" ? 1 : -1;
      const fallbackPosition = step > 0 ? -1 : 0;
      const nextPosition =
        (Math.max(currentPosition, fallbackPosition) + step + enabledIndexes.length) %
        enabledIndexes.length;
      nextIndex = enabledIndexes[nextPosition];
    }

    if (nextIndex !== null) {
      event.preventDefault();
      itemRefs.current[nextIndex]?.focus();
    }
  }

  function selectItem(item: RowActionItem) {
    if (item.disabled) return;
    closeMenu(true);
    void item.onSelect();
  }

  const menu = open ? (
    <div
      ref={menuRef}
      id={menuId}
      role="menu"
      aria-label={label}
      onKeyDown={handleMenuKeyDown}
      className="fixed z-[110] min-w-[188px] overflow-hidden rounded-xl border border-white/10 bg-surface-850/95 py-1.5 shadow-[0_18px_44px_-16px_rgba(0,0,0,0.9)] backdrop-blur-xl"
      style={{
        left: position.left,
        top: position.top,
        visibility: position.ready ? "visible" : "hidden",
      }}
    >
      {items.map((item, index) => (
        <div key={item.id}>
          {item.separator && (
            <div role="separator" className="mx-2 my-1 border-t border-white/10" />
          )}
          <button
            ref={(element) => {
              itemRefs.current[index] = element;
            }}
            type="button"
            role="menuitem"
            aria-label={item.ariaLabel}
            aria-disabled={item.disabled || undefined}
            disabled={item.disabled}
            onClick={() => selectItem(item)}
            className={`flex w-full items-center gap-2.5 px-3 py-2 text-left text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset ${
              item.danger
                ? "text-danger-300 hover:bg-danger-500/15 focus-visible:ring-danger-400/70"
                : "text-surface-200 hover:bg-white/10 focus-visible:ring-accent-400/60"
            } disabled:cursor-not-allowed disabled:opacity-40`}
          >
            <span aria-hidden="true" className="flex h-4 w-4 shrink-0 items-center justify-center">
              {item.icon}
            </span>
            <span>{item.label}</span>
          </button>
        </div>
      ))}
    </div>
  ) : null;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        title={label}
        onClick={() => setOpen((current) => !current)}
        className="inline-flex h-9 w-9 shrink-0 touch-manipulation items-center justify-center rounded-xl border border-white/10 bg-white/5 text-surface-300 transition-colors hover:border-white/20 hover:bg-white/10 hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent-400/60 [@media(pointer:coarse)]:h-11 [@media(pointer:coarse)]:w-11"
      >
        <MoreHorizontal aria-hidden="true" className="h-4 w-4" />
      </button>
      {menu ? createPortal(menu, document.body) : null}
    </>
  );
}
