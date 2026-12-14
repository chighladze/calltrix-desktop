import { useEffect, useSyncExternalStore } from "react";
import { useCallStore } from "../store/callStore";
import { callApi } from "../utils/api";
import {
  smoothAudioActivityLevel,
  shouldStartStandaloneMicMonitor,
  type AudioMeterType,
} from "../utils/audioMonitoring";

const AUDIO_LEVEL_POLL_INTERVAL_MS = 80;
const AUDIO_LEVEL_NOTIFY_DELTA = 0.002;

export class AudioActivityController {
  private readonly listeners = new Set<() => void>();
  private readonly pollLevel: () => Promise<number>;
  private interval: ReturnType<typeof setInterval> | null = null;
  private activeRequestId: number | null = null;
  private requestSequence = 0;
  private lifecycleGeneration = 0;
  private level = 0;
  private hasCallMediaOwnership = false;
  private standaloneMicMonitorRequested = false;
  private micMonitorOperation: Promise<void> = Promise.resolve();

  constructor(private readonly type: AudioMeterType) {
    this.pollLevel = type === "mic" ? callApi.getMicLevel : callApi.getSpeakerLevel;
  }

  readonly subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    if (this.listeners.size === 1) {
      this.start();
    }

    return () => {
      this.listeners.delete(listener);
      if (this.listeners.size === 0) {
        this.stop();
      }
    };
  };

  readonly getSnapshot = () => this.level;
  readonly getServerSnapshot = () => 0;

  setCallMediaOwnership(hasCallMediaOwnership: boolean) {
    if (this.hasCallMediaOwnership === hasCallMediaOwnership) {
      return;
    }
    this.hasCallMediaOwnership = hasCallMediaOwnership;
    this.synchronizeStandaloneMicMonitor();
  }

  private start() {
    this.synchronizeStandaloneMicMonitor();
    void this.poll();
    this.interval = setInterval(() => {
      void this.poll();
    }, AUDIO_LEVEL_POLL_INTERVAL_MS);
  }

  private stop() {
    if (this.interval !== null) {
      clearInterval(this.interval);
      this.interval = null;
    }
    this.lifecycleGeneration += 1;
    this.updateLevel(0);
    this.synchronizeStandaloneMicMonitor();
  }

  private synchronizeStandaloneMicMonitor() {
    if (this.type !== "mic") {
      return;
    }

    const shouldRun =
      this.listeners.size > 0 &&
      shouldStartStandaloneMicMonitor(this.type, this.hasCallMediaOwnership);
    if (shouldRun === this.standaloneMicMonitorRequested) {
      return;
    }
    this.standaloneMicMonitorRequested = shouldRun;

    const apply = () => (shouldRun ? callApi.startMicMonitor() : callApi.stopMicMonitor());
    this.micMonitorOperation = this.micMonitorOperation.then(apply, apply).catch(() => {
      // Native keeps the request and retries failed capture through meter polls.
      // Retain it here so unsubscribe/media acquisition still sends Stop.
    });
  }

  private async poll() {
    if (this.activeRequestId !== null || this.listeners.size === 0) {
      return;
    }

    if (this.type === "speaker" && !this.hasCallMediaOwnership) {
      this.updateLevel(0);
      return;
    }

    const requestId = ++this.requestSequence;
    const generation = this.lifecycleGeneration;
    this.activeRequestId = requestId;
    try {
      const rawLevel = await this.pollLevel();
      if (generation === this.lifecycleGeneration && this.activeRequestId === requestId && this.listeners.size > 0) {
        this.updateLevel(smoothAudioActivityLevel(this.level, rawLevel));
      }
    } catch {
      if (generation === this.lifecycleGeneration && this.activeRequestId === requestId && this.listeners.size > 0) {
        this.updateLevel(smoothAudioActivityLevel(this.level, 0));
      }
    } finally {
      if (this.activeRequestId === requestId) {
        this.activeRequestId = null;
      }
    }
  }

  private updateLevel(nextLevel: number) {
    if (nextLevel !== 0 && Math.abs(nextLevel - this.level) < AUDIO_LEVEL_NOTIFY_DELTA) {
      return;
    }
    if (nextLevel === this.level) {
      return;
    }

    this.level = nextLevel;
    this.listeners.forEach((listener) => listener());
  }
}

const microphoneActivity = new AudioActivityController("mic");
const speakerActivity = new AudioActivityController("speaker");

export function useAudioActivityLevel(type: AudioMeterType): number {
  const hasCallMediaOwnership = useCallStore((state) =>
    state.activeCalls.some((call) => call.state !== "idle" && call.state !== "disconnected")
  );
  const controller = type === "mic" ? microphoneActivity : speakerActivity;

  useEffect(() => {
    controller.setCallMediaOwnership(hasCallMediaOwnership);
  }, [controller, hasCallMediaOwnership]);

  return useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getServerSnapshot
  );
}
