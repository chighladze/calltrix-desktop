import { afterEach, describe, expect, it, vi } from "vitest";
import type { AppSettings } from "../types";
import {
  createVolumePersistenceController,
  type VolumeSettingsPatch,
} from "./volumePersistence";

function settings(overrides: Partial<AppSettings> = {}): AppSettings {
  return {
    volumeOutput: 0.5,
    volumeInput: 0.7,
    micAmplification: false,
    ...overrides,
  } as AppSettings;
}

async function flushPromises(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
}

afterEach(() => {
  vi.useRealTimers();
});

describe("volume persistence controller", () => {
  it("debounces and merges only fields changed in the latest batch", async () => {
    vi.useFakeTimers();
    let current = settings();
    const persist = vi.fn(async (patch: VolumeSettingsPatch) => ({
      ...current,
      ...patch,
    }));
    const controller = createVolumePersistenceController({
      persist,
      getCurrent: () => current,
      publishCanonical: (saved) => {
        current = saved;
      },
      onLatestSuccess: vi.fn(),
      onLatestFailure: vi.fn(),
    });

    controller.schedule({ volumeOutput: 0.8 });
    controller.schedule({ volumeInput: 0.6 });
    vi.advanceTimersByTime(299);
    expect(persist).not.toHaveBeenCalled();

    vi.advanceTimersByTime(1);
    await flushPromises();
    expect(persist).toHaveBeenCalledTimes(1);
    expect(persist).toHaveBeenCalledWith({
      volumeOutput: 0.8,
      volumeInput: 0.6,
    });
  });

  it("retries fields from a stale failed batch with the newer batch", async () => {
    vi.useFakeTimers();
    let current = settings();
    let rejectFirst!: (error: Error) => void;
    const persist = vi
      .fn<(patch: VolumeSettingsPatch) => Promise<AppSettings>>()
      .mockImplementationOnce(
        () => new Promise<AppSettings>((_resolve, reject) => {
          rejectFirst = reject;
        }),
      )
      .mockImplementationOnce(async (patch) => ({ ...current, ...patch }));
    const onFailure = vi.fn();
    const controller = createVolumePersistenceController({
      persist,
      getCurrent: () => current,
      publishCanonical: (saved) => {
        current = saved;
      },
      onLatestSuccess: vi.fn(),
      onLatestFailure: onFailure,
    });

    controller.schedule({ volumeOutput: 0.8 });
    vi.advanceTimersByTime(300);
    await flushPromises();
    expect(persist).toHaveBeenCalledTimes(1);

    controller.schedule({ volumeInput: 0.6 });
    vi.advanceTimersByTime(300);
    rejectFirst(new Error("transient write failure"));
    await flushPromises();

    expect(persist).toHaveBeenCalledTimes(2);
    expect(persist).toHaveBeenNthCalledWith(2, {
      volumeOutput: 0.8,
      volumeInput: 0.6,
    });
    expect(onFailure).not.toHaveBeenCalled();
  });

  it("rolls back the latest failed batch without retrying it on an unrelated edit", async () => {
    vi.useFakeTimers();
    let current = settings();
    const persist = vi
      .fn<(patch: VolumeSettingsPatch) => Promise<AppSettings>>()
      .mockRejectedValueOnce(new Error("write failed"))
      .mockImplementationOnce(async (patch) => ({ ...current, ...patch }));
    const onFailure = vi.fn();
    const controller = createVolumePersistenceController({
      persist,
      getCurrent: () => current,
      publishCanonical: (saved) => {
        current = saved;
      },
      onLatestSuccess: vi.fn(),
      onLatestFailure: onFailure,
    });

    controller.schedule({ volumeOutput: 0.8 });
    vi.advanceTimersByTime(300);
    await flushPromises();
    expect(onFailure).toHaveBeenCalledTimes(1);

    controller.schedule({ volumeInput: 0.6 });
    vi.advanceTimersByTime(300);
    await flushPromises();
    expect(persist).toHaveBeenNthCalledWith(2, { volumeInput: 0.6 });
  });

  it("reports a queued latest failure before a redundant no-op drains", async () => {
    vi.useFakeTimers();
    let resolveFirst!: (settings: AppSettings) => void;
    const persist = vi
      .fn<(patch: VolumeSettingsPatch) => Promise<AppSettings>>()
      .mockImplementationOnce(
        () => new Promise<AppSettings>((resolve) => {
          resolveFirst = resolve;
        }),
      )
      .mockRejectedValueOnce(new Error("latest write failed"));
    const onFailure = vi.fn();
    const onNoop = vi.fn();
    const controller = createVolumePersistenceController({
      persist,
      getCurrent: () => settings(),
      publishCanonical: vi.fn(),
      onLatestSuccess: vi.fn(),
      onLatestFailure: onFailure,
      onLatestNoop: onNoop,
    });

    controller.schedule({ volumeOutput: 0.55 });
    vi.advanceTimersByTime(300);
    await flushPromises();

    controller.schedule({ volumeOutput: 0.8 });
    vi.advanceTimersByTime(300);
    controller.schedule({ volumeInput: 0.6 });
    vi.advanceTimersByTime(300);

    resolveFirst(settings({ volumeOutput: 0.55 }));
    await flushPromises();
    await flushPromises();

    expect(persist).toHaveBeenCalledTimes(2);
    expect(persist).toHaveBeenNthCalledWith(2, {
      volumeOutput: 0.8,
      volumeInput: 0.6,
    });
    expect(onFailure).toHaveBeenCalledTimes(1);
    expect(onNoop).toHaveBeenCalledTimes(1);
  });

  it("publishes a completed save after dispose without touching local UI", async () => {
    vi.useFakeTimers();
    const canonical = settings({ volumeInput: 0.8 });
    const publishCanonical = vi.fn();
    const onSuccess = vi.fn();
    const onFailure = vi.fn();
    const controller = createVolumePersistenceController({
      persist: vi.fn(async () => canonical),
      getCurrent: () => settings(),
      publishCanonical,
      onLatestSuccess: onSuccess,
      onLatestFailure: onFailure,
    });

    controller.schedule({ volumeInput: 0.8 });
    controller.dispose();
    vi.advanceTimersByTime(300);
    await flushPromises();

    expect(publishCanonical).toHaveBeenCalledWith(canonical);
    expect(onSuccess).not.toHaveBeenCalled();
    expect(onFailure).not.toHaveBeenCalled();
  });
});
