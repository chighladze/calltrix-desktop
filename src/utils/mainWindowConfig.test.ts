import { describe, expect, it } from "vitest";
import tauriConfig from "../../src-tauri/tauri.conf.json";

describe("main window configuration", () => {
  it("enforces the supported compact design floor", () => {
    const [mainWindow] = tauriConfig.app.windows;

    expect(mainWindow.minWidth).toBe(320);
    expect(mainWindow.minHeight).toBe(600);
    expect(mainWindow.width).toBeGreaterThanOrEqual(mainWindow.minWidth);
    expect(mainWindow.height).toBeGreaterThanOrEqual(mainWindow.minHeight);
  });
});
