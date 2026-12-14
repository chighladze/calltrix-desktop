import { describe, expect, it, vi } from "vitest";
import { restoreDialogFocus } from "./dialogFocus";

function focusTarget(isConnected: boolean) {
  return {
    isConnected,
    focus: vi.fn(),
  };
}

describe("dialog focus restoration", () => {
  it("returns focus to the original trigger when it still exists", () => {
    const previous = focusTarget(true);
    const fallback = focusTarget(true);

    restoreDialogFocus(previous, fallback);

    expect(previous.focus).toHaveBeenCalledOnce();
    expect(fallback.focus).not.toHaveBeenCalled();
  });

  it("uses a stable fallback after a destructive action removes the trigger", () => {
    const previous = focusTarget(false);
    const fallback = focusTarget(true);

    restoreDialogFocus(previous, fallback);

    expect(previous.focus).not.toHaveBeenCalled();
    expect(fallback.focus).toHaveBeenCalledOnce();
  });
});
