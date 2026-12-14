import { Wrench } from "lucide-react";
import {
    Checkbox,
    SectionTitle,
    SettingsLayout,
    SettingsLoading,
} from "../../components/settings/FormWidgets";
import { useSettingsForm } from "../../hooks/useSettingsForm";

export function AdvancedSettingsPage() {
  const { settings, saving, dirty, saveStatus, saveError, set, handleSave } = useSettingsForm();

  if (!settings) return <SettingsLoading />;

  return (
    <SettingsLayout
      title="Advanced"
      icon={<Wrench size={14} className="text-primary-400" />}
      saving={saving}
      dirty={dirty}
      saveStatus={saveStatus}
      saveError={saveError}
      onSave={handleSave}
    >
      <SectionTitle>Runtime</SectionTitle>
      <div className="space-y-3">
        <Checkbox
          label="Enable Local DTMF Tone"
          checked={settings.localDtmf}
          onChange={(v) => set("localDtmf", v)}
          description="Play local key tone while sending DTMF"
        />
      </div>

      <SectionTitle>Messaging</SectionTitle>
      <div className="space-y-3">
        <Checkbox
          label="Disable Messaging"
          checked={settings.disableMessaging}
          onChange={(v) => set("disableMessaging", v)}
          description="Hide Messages tab and block messaging screen"
        />
      </div>
    </SettingsLayout>
  );
}
