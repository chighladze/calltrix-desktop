import type { AppSettings } from "../types";

export type VolumeSettingsPatch = Partial<
  Pick<AppSettings, "volumeOutput" | "volumeInput" | "micAmplification">
>;

interface VolumePersistenceOptions {
  persist: (patch: VolumeSettingsPatch) => Promise<AppSettings>;
  getCurrent: () => AppSettings | null;
  publishCanonical: (settings: AppSettings) => void;
  onLatestSuccess: (settings: AppSettings) => void;
  onLatestFailure: (settings: AppSettings | null, error: unknown) => void;
  onLatestNoop?: (settings: AppSettings | null) => void;
  delayMs?: number;
}

export interface VolumePersistenceController {
  schedule: (patch: VolumeSettingsPatch) => void;
  isBusy: () => boolean;
  mount: () => void;
  dispose: () => void;
}

export function createVolumePersistenceController(
  options: VolumePersistenceOptions,
): VolumePersistenceController {
  const delayMs = options.delayMs ?? 300;
  let pendingPatch: VolumeSettingsPatch = {};
  let timer: ReturnType<typeof setTimeout> | null = null;
  let revision = 0;
  let mounted = true;
  let chain: Promise<void> = Promise.resolve();

  const hasFields = (patch: VolumeSettingsPatch) => Object.keys(patch).length > 0;

  const schedule = (patch: VolumeSettingsPatch) => {
    pendingPatch = { ...pendingPatch, ...patch };
    if (timer) clearTimeout(timer);
    revision += 1;

    const scheduledTimer = setTimeout(() => {
      const persist = async () => {
        const operationRevision = revision;
        const patchToPersist = pendingPatch;
        pendingPatch = {};

        if (!hasFields(patchToPersist)) {
          if (timer === scheduledTimer) timer = null;
          if (mounted && revision === operationRevision) {
            options.onLatestNoop?.(options.getCurrent());
          }
          return;
        }

        const previousSettings = options.getCurrent();
        try {
          const savedSettings = await options.persist(patchToPersist);
          options.publishCanonical(savedSettings);
          if (mounted && revision === operationRevision) {
            options.onLatestSuccess(savedSettings);
          }
        } catch (error) {
          const hasNewerBatch = revision !== operationRevision &&
            (hasFields(pendingPatch) || timer !== scheduledTimer);
          if (hasNewerBatch) {
            // Retry failed older fields together with the newer batch. Values
            // from the newer batch win when both changed the same setting.
            pendingPatch = { ...patchToPersist, ...pendingPatch };
          }
          if (mounted && revision === operationRevision) {
            // The latest failed batch is rolled back and is not retried behind
            // an unrelated future edit without the user knowing.
            options.onLatestFailure(previousSettings, error);
          }
        } finally {
          if (timer === scheduledTimer) timer = null;
        }
      };

      chain = chain.then(persist, persist);
    }, delayMs);
    timer = scheduledTimer;
  };

  return {
    schedule,
    isBusy: () => timer !== null,
    mount: () => {
      mounted = true;
    },
    dispose: () => {
      mounted = false;
      revision += 1;
    },
  };
}
