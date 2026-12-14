export const BACKSPACE_HOLD_DELAY_MS = 360;
export const BACKSPACE_REPEAT_INTERVAL_MS = 90;

interface RepeatTimers {
  setTimeout: (callback: () => void, delay: number) => number;
  clearTimeout: (id: number) => void;
  setInterval: (callback: () => void, delay: number) => number;
  clearInterval: (id: number) => void;
}

export interface BackspaceRepeatController {
  pressStart: () => void;
  pressEnd: () => void;
  click: () => void;
  dispose: () => void;
}

const browserTimers: RepeatTimers = {
  setTimeout: (callback, delay) =>
    globalThis.setTimeout(callback, delay) as unknown as number,
  clearTimeout: (id) => globalThis.clearTimeout(id),
  setInterval: (callback, delay) =>
    globalThis.setInterval(callback, delay) as unknown as number,
  clearInterval: (id) => globalThis.clearInterval(id),
};

export function createBackspaceRepeatController(
  onBackspace: () => void,
  timers: RepeatTimers = browserTimers,
): BackspaceRepeatController {
  let holdDelayId: number | null = null;
  let repeatIntervalId: number | null = null;
  let repeatedDuringPress = false;

  const clearTimers = () => {
    if (holdDelayId !== null) {
      timers.clearTimeout(holdDelayId);
      holdDelayId = null;
    }
    if (repeatIntervalId !== null) {
      timers.clearInterval(repeatIntervalId);
      repeatIntervalId = null;
    }
  };

  return {
    pressStart() {
      clearTimers();
      repeatedDuringPress = false;
      holdDelayId = timers.setTimeout(() => {
        holdDelayId = null;
        repeatedDuringPress = true;
        onBackspace();
        repeatIntervalId = timers.setInterval(
          onBackspace,
          BACKSPACE_REPEAT_INTERVAL_MS,
        );
      }, BACKSPACE_HOLD_DELAY_MS);
    },
    pressEnd() {
      clearTimers();
    },
    click() {
      if (repeatedDuringPress) {
        repeatedDuringPress = false;
        return;
      }
      onBackspace();
    },
    dispose() {
      clearTimers();
    },
  };
}
