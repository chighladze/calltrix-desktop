export interface StoredWindowPosition {
  x: number;
  y: number;
}

export interface PhysicalWindowSize {
  width: number;
  height: number;
}

export interface MonitorWorkArea {
  position: StoredWindowPosition;
  size: PhysicalWindowSize;
}

export const MAIN_WINDOW_POSITION_KEY = "calltrix/window-position";
const WINDOWS_MINIMIZED_COORDINATE = -30_000;
const MIN_VISIBLE_WINDOW_EDGE = 48;

export function canUseTauriWindowApi(runtime: unknown): runtime is Record<string, unknown> {
  return (
    typeof runtime === "object" &&
    runtime !== null &&
    ("__TAURI_INTERNALS__" in runtime || "__TAURI__" in runtime)
  );
}

export function shouldPersistMainWindowPosition(label: string): boolean {
  return label === "main";
}

export function isPersistableMainWindowPosition(position: StoredWindowPosition): boolean {
  return (
    Number.isFinite(position.x) &&
    Number.isFinite(position.y) &&
    !(
      position.x <= WINDOWS_MINIMIZED_COORDINATE &&
      position.y <= WINDOWS_MINIMIZED_COORDINATE
    )
  );
}

export function isWindowPositionVisible(
  position: StoredWindowPosition,
  windowSize: PhysicalWindowSize,
  monitorWorkAreas: MonitorWorkArea[],
): boolean {
  if (
    !isPersistableMainWindowPosition(position) ||
    !Number.isFinite(windowSize.width) ||
    !Number.isFinite(windowSize.height) ||
    windowSize.width <= 0 ||
    windowSize.height <= 0
  ) {
    return false;
  }

  const requiredWidth = Math.min(MIN_VISIBLE_WINDOW_EDGE, windowSize.width);
  const requiredHeight = Math.min(MIN_VISIBLE_WINDOW_EDGE, windowSize.height);
  const windowRight = position.x + windowSize.width;
  const windowBottom = position.y + windowSize.height;

  return monitorWorkAreas.some((workArea) => {
    const monitorRight = workArea.position.x + workArea.size.width;
    const monitorBottom = workArea.position.y + workArea.size.height;
    const overlapWidth = Math.max(
      0,
      Math.min(windowRight, monitorRight) - Math.max(position.x, workArea.position.x),
    );
    const overlapHeight = Math.max(
      0,
      Math.min(windowBottom, monitorBottom) - Math.max(position.y, workArea.position.y),
    );

    return overlapWidth >= requiredWidth && overlapHeight >= requiredHeight;
  });
}

export function parseStoredWindowPosition(raw: string | null): StoredWindowPosition | null {
  if (!raw) return null;

  try {
    const value: unknown = JSON.parse(raw);
    if (
      typeof value === "object" &&
      value !== null &&
      "x" in value &&
      "y" in value &&
      Number.isFinite(value.x) &&
      Number.isFinite(value.y)
    ) {
      const position = {
        x: Number(value.x),
        y: Number(value.y),
      };
      return isPersistableMainWindowPosition(position) ? position : null;
    }
  } catch {
    // Ignore malformed persisted window state.
  }

  return null;
}
