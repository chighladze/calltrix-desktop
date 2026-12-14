import { describe, expect, it } from "vitest";
import {
  canUseTauriWindowApi,
  isPersistableMainWindowPosition,
  isWindowPositionVisible,
  parseStoredWindowPosition,
  shouldPersistMainWindowPosition,
} from "./windowPosition";

describe("main window position persistence", () => {
  it("detects both module API and legacy global Tauri runtimes", () => {
    expect(canUseTauriWindowApi({ __TAURI_INTERNALS__: {} })).toBe(true);
    expect(canUseTauriWindowApi({ __TAURI__: {} })).toBe(true);
    expect(canUseTauriWindowApi({})).toBe(false);
    expect(canUseTauriWindowApi(null)).toBe(false);
  });

  it("is scoped to the main window so auxiliary windows keep separate state", () => {
    expect(shouldPersistMainWindowPosition("main")).toBe(true);
    expect(shouldPersistMainWindowPosition("notes")).toBe(false);
    expect(shouldPersistMainWindowPosition("incoming-call")).toBe(false);
  });

  it("accepts only finite physical coordinates", () => {
    expect(parseStoredWindowPosition('{"x":220,"y":90}')).toEqual({
      x: 220,
      y: 90,
    });
    expect(parseStoredWindowPosition('{"x":"220","y":90}')).toBeNull();
    expect(parseStoredWindowPosition('{"x":null,"y":90}')).toBeNull();
    expect(parseStoredWindowPosition("{broken")).toBeNull();
    expect(parseStoredWindowPosition(null)).toBeNull();
  });

  it("rejects the Windows minimized-window sentinel", () => {
    expect(isPersistableMainWindowPosition({ x: -32_000, y: -32_000 })).toBe(false);
    expect(parseStoredWindowPosition('{"x":-32000,"y":-32000}')).toBeNull();
    expect(isPersistableMainWindowPosition({ x: -1920, y: 40 })).toBe(true);
  });

  it("requires a useful part of the window to intersect an active monitor", () => {
    const monitors = [
      { position: { x: 0, y: 0 }, size: { width: 1920, height: 1040 } },
      { position: { x: -1280, y: -200 }, size: { width: 1280, height: 1024 } },
    ];
    const windowSize = { width: 320, height: 600 };

    expect(isWindowPositionVisible({ x: 800, y: 200 }, windowSize, monitors)).toBe(true);
    expect(isWindowPositionVisible({ x: -1200, y: -100 }, windowSize, monitors)).toBe(true);
    expect(isWindowPositionVisible({ x: 4000, y: 200 }, windowSize, monitors)).toBe(false);
    expect(isWindowPositionVisible({ x: 1900, y: 1020 }, windowSize, monitors)).toBe(false);
    expect(isWindowPositionVisible({ x: -32_000, y: -32_000 }, windowSize, monitors)).toBe(false);
  });
});
