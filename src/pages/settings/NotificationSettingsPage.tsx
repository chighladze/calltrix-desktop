import { Bell } from "lucide-react";
import {
    Checkbox,
    SectionTitle,
    SettingsLayout,
    SettingsLoading,
} from "../../components/settings/FormWidgets";
import { useSettingsForm } from "../../hooks/useSettingsForm";

export function NotificationSettingsPage() {
  const { settings, saving, dirty, saveStatus, saveError, set, handleSave } = useSettingsForm();

  if (!settings) return <SettingsLoading />;

  return (
    <SettingsLayout
      title="Notifications"
      icon={<Bell size={14} className="text-primary-400" />}
      saving={saving}
      dirty={dirty}
      saveStatus={saveStatus}
      saveError={saveError}
      onSave={handleSave}
    >
      {/* ── Incoming Call Behavior ── */}
      <SectionTitle>Incoming Call Behavior</SectionTitle>
      <div className="space-y-3">
        <Checkbox
          label="Enable Desktop Notifications"
          checked={settings.enableNotifications}
          onChange={(v) => set("enableNotifications", v)}
          description="Show system notifications for incoming activity"
        />
        <Checkbox
          label="Enable Sounds"
          checked={settings.enableSounds}
          onChange={(v) => set("enableSounds", v)}
          description="Play sounds for call and status events"
        />
        <Checkbox
          label="Bring to Front on Incoming Call"
          checked={settings.bringToFrontOnIncoming}
          onChange={(v) => set("bringToFrontOnIncoming", v)}
          description="Bring Calltrix window to front when an incoming call arrives"
        />
        <Checkbox
          label="Random Incoming Popup Position"
          checked={settings.randomPopupPosition}
          onChange={(v) => set("randomPopupPosition", v)}
          description="Show incoming popup on different monitor positions"
        />
      </div>
    </SettingsLayout>
  );
}
