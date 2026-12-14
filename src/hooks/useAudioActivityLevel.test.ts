import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../utils/api", () => ({
  callApi: {
    getMicLevel: vi.fn().mockResolvedValue(0),
    getSpeakerLevel: vi.fn().mockResolvedValue(0),
    startMicMonitor: vi.fn(),
    stopMicMonitor: vi.fn().mockResolvedValue(undefined),
  },
}));

import { callApi } from "../utils/api";
import { AudioActivityController } from "./useAudioActivityLevel";

describe("idle capture request ownership", () => {
  it("shares capture and sampling between meters and ignores retired reads", async () => {
    let finish!: (level: number) => void;
    vi.mocked(callApi.getMicLevel).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    const controller = new AudioActivityController("mic");
    const first = controller.subscribe(vi.fn());
    const second = controller.subscribe(vi.fn());
    await vi.advanceTimersByTimeAsync(160);
    expect(callApi.getMicLevel).toHaveBeenCalledTimes(1);
    expect(callApi.startMicMonitor).toHaveBeenCalledTimes(1);
    first();
    expect(callApi.stopMicMonitor).not.toHaveBeenCalled();
    second();
    const replacement = controller.subscribe(vi.fn());
    await vi.advanceTimersByTimeAsync(160);
    expect(callApi.getMicLevel).toHaveBeenCalledTimes(1);
    finish(1);
    await vi.advanceTimersByTimeAsync(0);
    expect(controller.getSnapshot()).toBe(0);
    replacement();
  });
  beforeEach(() => {
    vi.useFakeTimers();
    vi.clearAllMocks();
    vi.mocked(callApi.startMicMonitor).mockRejectedValue(new Error("synthetic-open-failure"));
  });
  afterEach(() => vi.useRealTimers());

  it("stops native recovery when the last meter unsubscribes after an open failure", async () => {
    const controller = new AudioActivityController("mic");
    const unsubscribe = controller.subscribe(vi.fn());
    await vi.advanceTimersByTimeAsync(0);
    expect(callApi.startMicMonitor).toHaveBeenCalledTimes(1);
    unsubscribe();
    await vi.advanceTimersByTimeAsync(0);
    expect(callApi.stopMicMonitor).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("stops pending native recovery when a call claims audio after an open failure", async () => {
    const controller = new AudioActivityController("mic");
    const unsubscribe = controller.subscribe(vi.fn());
    await vi.advanceTimersByTimeAsync(0);
    controller.setCallMediaOwnership(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(callApi.stopMicMonitor).toHaveBeenCalledTimes(1);
    unsubscribe();
  });
});
