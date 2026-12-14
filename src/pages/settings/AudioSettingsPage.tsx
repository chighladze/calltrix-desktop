import { Volume2 } from "lucide-react";
import { MicrophoneResetButton } from "../../components/MicrophoneResetButton";
import {
    Checkbox,
    FormSelect,
    SectionTitle,
    SettingsLayout,
    SettingsLoading,
    Slider,
} from "../../components/settings/FormWidgets";
import { useSettingsForm } from "../../hooks/useSettingsForm";
import {
  DEFAULT_MICROPHONE_BOOST_ENABLED,
  DEFAULT_MICROPHONE_VOLUME_PERCENT,
  getMicrophoneVolumeGuidance,
  isRecommendedMicrophoneConfiguration,
  persistedVolumeToUiPercent,
} from "../../utils/microphoneVolume";

export function AudioSettingsPage() {
  const { settings, devices, saving, dirty, saveStatus, saveError, set, handleSave } =
    useSettingsForm(true);

  if (!settings) return <SettingsLoading />;

  const inputDevices = devices.filter((d) => d.isInput);
  const outputDevices = devices.filter((d) => !d.isInput || d.isOutput);
  const microphoneVolume = persistedVolumeToUiPercent(
    settings.volumeInput,
    DEFAULT_MICROPHONE_VOLUME_PERCENT,
  );
  const microphoneGuidance = getMicrophoneVolumeGuidance(
    microphoneVolume,
    settings.micAmplification,
  );
  const microphoneIsRecommended = isRecommendedMicrophoneConfiguration(
    microphoneVolume,
    settings.micAmplification,
  );

  const resetMicrophoneToRecommended = () => {
    set("volumeInput", DEFAULT_MICROPHONE_VOLUME_PERCENT / 100);
    set("micAmplification", DEFAULT_MICROPHONE_BOOST_ENABLED);
  };

  return (
    <SettingsLayout
      title="Audio"
      icon={<Volume2 size={14} className="text-primary-400" />}
      saving={saving}
      dirty={dirty}
      saveStatus={saveStatus}
      saveError={saveError}
      onSave={handleSave}
    >
      {/* ── Audio Devices ── */}
      <SectionTitle>Audio Devices</SectionTitle>
      <div className="space-y-3">
        <FormSelect
          label="Speaker"
          value={settings.audioOutputDevice}
          options={[
            { value: "", label: "Default" },
            ...outputDevices.map((d) => ({ value: d.id, label: d.name })),
          ]}
          onChange={(v) => set("audioOutputDevice", v)}
        />
        <FormSelect
          label="Microphone"
          value={settings.audioInputDevice}
          options={[
            { value: "", label: "Default" },
            ...inputDevices.map((d) => ({ value: d.id, label: d.name })),
          ]}
          onChange={(v) => set("audioInputDevice", v)}
        />
      </div>

      {/* ── Volume Levels ── */}
      <SectionTitle>Volume Levels</SectionTitle>
      <div className="space-y-3">
        <Slider
          label="Ring Volume"
          value={persistedVolumeToUiPercent(settings.volumeRing, 100)}
          onChange={(v) => set("volumeRing", v / 100)}
        />
        <Slider
          label="Speaker Volume"
          value={persistedVolumeToUiPercent(settings.volumeOutput, 100)}
          onChange={(v) => set("volumeOutput", v / 100)}
        />
        <Slider
          label="Microphone Volume"
          value={microphoneVolume}
          onChange={(v) => set("volumeInput", v / 100)}
          guidance={microphoneGuidance}
        />
        <Checkbox
          label="Microphone Boost"
          checked={settings.micAmplification}
          onChange={(v) => set("micAmplification", v)}
        />
        <div className="flex justify-end">
          <MicrophoneResetButton
            disabled={saving}
            isRecommended={microphoneIsRecommended}
            onClick={resetMicrophoneToRecommended}
          />
        </div>
      </div>
    </SettingsLayout>
  );
}
