import { Globe } from "lucide-react";
import {
  NumberInput,
  SectionTitle,
  SettingsLayout,
  SettingsLoading,
} from "../../components/settings/FormWidgets";
import { useSettingsForm } from "../../hooks/useSettingsForm";

export function NetworkSettingsPage() {
  const { settings, saving, dirty, saveStatus, saveError, set, handleSave } = useSettingsForm();

  const rangeError = settings
    ? settings.rtpPortMin === 0 && settings.rtpPortMax === 0
      ? null
      : settings.rtpPortMin > settings.rtpPortMax
        ? "RTP Port Min must be less than or equal to RTP Port Max."
        : null
    : null;

  if (!settings) return <SettingsLoading />;

  const handleSaveValidated = async () => {
    if (rangeError) return;
    await handleSave();
  };

  return (
    <SettingsLayout
      title="Network"
      icon={<Globe size={14} className="text-primary-400" />}
      saving={saving}
      dirty={dirty && !rangeError}
      saveStatus={saveStatus}
      saveError={rangeError ?? saveError}
      onSave={handleSaveValidated}
    >
      {/* ── RTP Ports ── */}
      <SectionTitle>Media Ports</SectionTitle>
      <div className="card p-3 sm:p-4 space-y-3">
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <NumberInput
            label="RTP Port Min (0 = auto)"
            value={settings.rtpPortMin}
            onChange={(v) => set("rtpPortMin", v)}
            min={0}
            max={65535}
          />
          <NumberInput
            label="RTP Port Max"
            value={settings.rtpPortMax}
            onChange={(v) => set("rtpPortMax", v)}
            min={0}
            max={65535}
          />
        </div>
        <div className="text-[10px] sm:text-xs text-surface-500">
          Use 0/0 for automatic OS-assigned RTP ports.
        </div>
      </div>
      {rangeError && (
        <div className="text-[10px] sm:text-xs text-danger-400">
          {rangeError}
        </div>
      )}
    </SettingsLayout>
  );
}
