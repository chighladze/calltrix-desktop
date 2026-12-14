import { afterEach, describe, expect, it, vi } from "vitest";
import {
  BACKSPACE_HOLD_DELAY_MS,
  BACKSPACE_REPEAT_INTERVAL_MS,
  createBackspaceRepeatController,
} from "./backspaceRepeat";

describe("backspace repeat controller", () => {
  afterEach(() => vi.useRealTimers());

  it("deletes once for a short click", () => {
    vi.useFakeTimers();
    const onBackspace = vi.fn();
    const controller = createBackspaceRepeatController(onBackspace);

    controller.pressStart();
    vi.advanceTimersByTime(BACKSPACE_HOLD_DELAY_MS - 1);
    controller.pressEnd();
    controller.click();

    expect(onBackspace).toHaveBeenCalledTimes(1);
    controller.dispose();
  });

  it("deletes sequentially while held and suppresses the release click", () => {
    vi.useFakeTimers();
    const onBackspace = vi.fn();
    const controller = createBackspaceRepeatController(onBackspace);

    controller.pressStart();
    vi.advanceTimersByTime(
      BACKSPACE_HOLD_DELAY_MS + BACKSPACE_REPEAT_INTERVAL_MS * 2,
    );
    controller.pressEnd();
    controller.click();

    expect(onBackspace).toHaveBeenCalledTimes(3);
    controller.dispose();
  });
});
