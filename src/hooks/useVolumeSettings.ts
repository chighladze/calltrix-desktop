import { useCallback, useEffect, useRef, useState } from "react";
import { useAppStore } from "../store/appStore";
import type { AppSettings } from "../types";
import { settingsApi } from "../utils/api";
import {
  DEFAULT_MICROPHONE_BOOST_ENABLED,
  DEFAULT_MICROPHONE_VOLUME_PERCENT,
  persistedVolumeToUiPercent,
} from "../utils/microphoneVolume";
import {
  createVolumePersistenceController,
  type VolumePersistenceController,
} from "../utils/volumePersistence";

interface VolumeSettingsControls {
  speakerVolume: number;
  microphoneVolume: number;
  microphoneBoost: boolean;
  saveError: string | null;
  changeSpeakerVolume: (value: number) => void;
  changeMicrophoneVolume: (value: number) => void;
  changeMicrophoneBoost: (value: boolean) => void;
  resetMicrophoneToRecommended: () => void;
}

export function useVolumeSettings(errorContext: string): VolumeSettingsControls {
  const { settings, setSettings } = useAppStore();
  const [speakerVolume, setSpeakerVolume] = useState(() =>
    persistedVolumeToUiPercent(settings?.volumeOutput, 100),
  );
  const [microphoneVolume, setMicrophoneVolume] = useState(() =>
    persistedVolumeToUiPercent(
      settings?.volumeInput,
      DEFAULT_MICROPHONE_VOLUME_PERCENT,
    ),
  );
  const [microphoneBoost, setMicrophoneBoost] = useState(
    () => settings?.micAmplification ?? false,
  );
  const [saveError, setSaveError] = useState<string | null>(null);
  const controller = useRef<VolumePersistenceController | null>(null);

  const synchronizeLocal = useCallback((persisted: AppSettings) => {
    setSpeakerVolume(persistedVolumeToUiPercent(persisted.volumeOutput, 100));
    setMicrophoneVolume(persistedVolumeToUiPercent(
      persisted.volumeInput,
      DEFAULT_MICROPHONE_VOLUME_PERCENT,
    ));
    setMicrophoneBoost(persisted.micAmplification ?? false);
  }, []);

  if (!controller.current) {
    controller.current = createVolumePersistenceController({
      persist: (patch) => settingsApi.patch(patch),
      getCurrent: () => useAppStore.getState().settings,
      publishCanonical: setSettings,
      onLatestSuccess: (savedSettings) => {
        synchronizeLocal(savedSettings);
        setSaveError(null);
      },
      onLatestFailure: (persistedSettings, error) => {
        if (persistedSettings) synchronizeLocal(persistedSettings);
        console.error(`Failed to save ${errorContext} volume:`, error);
        setSaveError("Audio levels were not saved. Previous values restored.");
      },
      onLatestNoop: (persistedSettings) => {
        if (persistedSettings) synchronizeLocal(persistedSettings);
      },
    });
  }

  useEffect(() => {
    const persistence = controller.current;
    persistence?.mount();
    return () => persistence?.dispose();
  }, []);

  useEffect(() => {
    if (!settings || controller.current?.isBusy()) return;
    synchronizeLocal(settings);
  }, [settings, synchronizeLocal]);

  const changeSpeakerVolume = useCallback((value: number) => {
    setSaveError(null);
    setSpeakerVolume(value);
    controller.current?.schedule({ volumeOutput: value / 100 });
  }, []);

  const changeMicrophoneVolume = useCallback((value: number) => {
    setSaveError(null);
    setMicrophoneVolume(value);
    controller.current?.schedule({ volumeInput: value / 100 });
  }, []);

  const changeMicrophoneBoost = useCallback((value: boolean) => {
    setSaveError(null);
    setMicrophoneBoost(value);
    controller.current?.schedule({ micAmplification: value });
  }, []);

  const resetMicrophoneToRecommended = useCallback(() => {
    setSaveError(null);
    setMicrophoneVolume(DEFAULT_MICROPHONE_VOLUME_PERCENT);
    setMicrophoneBoost(DEFAULT_MICROPHONE_BOOST_ENABLED);
    controller.current?.schedule({
      volumeInput: DEFAULT_MICROPHONE_VOLUME_PERCENT / 100,
      micAmplification: DEFAULT_MICROPHONE_BOOST_ENABLED,
    });
  }, []);

  return {
    speakerVolume,
    microphoneVolume,
    microphoneBoost,
    saveError,
    changeSpeakerVolume,
    changeMicrophoneVolume,
    changeMicrophoneBoost,
    resetMicrophoneToRecommended,
  };
}
