import { useEffect, useRef, useState } from "react";

export interface MenuItem {
  label: string;
  onClick: () => void;
  danger?: boolean;
  disabled?: boolean;
  separator?: boolean;
}

interface ContextMenuProps {
  items: MenuItem[];
  children: React.ReactNode;
  onDoubleContextMenu?: () => void;
}

/**
 * Wraps children with a right-click context menu.
 * Usage:
 *   <ContextMenu items={[{ label: "Call", onClick: () => {} }]}>
 *     <div>Right-click me</div>
 *   </ContextMenu>
 */
export function ContextMenu({ items, children, onDoubleContextMenu }: ContextMenuProps) {
  const [visible, setVisible] = useState(false);
  const [pos, setPos] = useState({ x: 0, y: 0 });
  const menuRef = useRef<HTMLDivElement>(null);
  const pendingOpenRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const handleContextMenu = (e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();

    if (onDoubleContextMenu) {
      if (pendingOpenRef.current) {
        clearTimeout(pendingOpenRef.current);
        pendingOpenRef.current = null;
        setVisible(false);
        onDoubleContextMenu();
        return;
      }

      pendingOpenRef.current = setTimeout(() => {
        setPos({ x: e.clientX, y: e.clientY });
        setVisible(true);
        pendingOpenRef.current = null;
      }, 220);
      return;
    }

    // Position relative to viewport
    setPos({ x: e.clientX, y: e.clientY });
    setVisible(true);
  };

  useEffect(() => {
    return () => {
      if (pendingOpenRef.current) {
        clearTimeout(pendingOpenRef.current);
      }
    };
  }, []);

  // Close on click outside or on escape
  useEffect(() => {
    if (!visible) return;

    const handleClick = () => setVisible(false);
    const handleKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setVisible(false);
    };

    // Delay to avoid immediate close from the same click
    const timer = setTimeout(() => {
      document.addEventListener("click", handleClick);
      document.addEventListener("contextmenu", handleClick);
      document.addEventListener("keydown", handleKey);
    }, 10);

    return () => {
      clearTimeout(timer);
      document.removeEventListener("click", handleClick);
      document.removeEventListener("contextmenu", handleClick);
      document.removeEventListener("keydown", handleKey);
    };
  }, [visible, pos]);

  // Adjust position if menu overflows viewport
  useEffect(() => {
    if (!visible || !menuRef.current) return;
    const rect = menuRef.current.getBoundingClientRect();
    const newPos = { ...pos };
    if (rect.right > window.innerWidth) {
      newPos.x = window.innerWidth - rect.width - 8;
    }
    if (rect.bottom > window.innerHeight) {
      newPos.y = window.innerHeight - rect.height - 8;
    }
    if (newPos.x !== pos.x || newPos.y !== pos.y) {
      setPos(newPos);
    }
  }, [visible, pos]);

  return (
    <>
      <div onContextMenu={handleContextMenu}>
        {children}
      </div>

      {visible && (
        <div
          ref={menuRef}
          className="fixed z-[100] min-w-[140px] py-1 bg-surface-800 border border-surface-700 rounded-lg shadow-xl shadow-black/50 animate-fade-in"
          style={{ left: pos.x, top: pos.y }}
        >
          {items.map((item, i) => {
            return (
              <div key={i}>
                {item.separator && <div className="my-1 border-t border-surface-700" />}
              <button
                onClick={() => {
                  setVisible(false);
                  if (!item.disabled) item.onClick();
                }}
                disabled={item.disabled}
                className={`w-full text-left px-3 py-1.5 text-xs transition-colors
                  ${item.danger
                    ? "text-danger-400 hover:bg-danger-600/15"
                    : "text-surface-200 hover:bg-surface-700"
                  }
                  ${item.disabled ? "opacity-40 cursor-not-allowed" : "cursor-pointer"}
                `}
              >
                {item.label}
              </button>
              </div>
            );
          })}
        </div>
      )}
    </>
  );
}
