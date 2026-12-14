import { Settings } from "lucide-react";
import {
    Checkbox,
    FormSelect,
    SectionTitle,
    SettingsLayout,
    SettingsLoading,
} from "../../components/settings/FormWidgets";
import { useSettingsForm } from "../../hooks/useSettingsForm";
import type { DefaultListAction, Theme, TimeFormat } from "../../types";
import { THEME_OPTIONS } from "../../utils/theme";

export function GeneralSettingsPage() {
  const { settings, saving, dirty, saveStatus, saveError, set, handleSave } = useSettingsForm();

  if (!settings) return <SettingsLoading />;

  return (
    <SettingsLayout
      title="General"
      icon={<Settings size={14} className="text-primary-400" />}
      saving={saving}
      dirty={dirty}
      saveStatus={saveStatus}
      saveError={saveError}
      onSave={handleSave}
    >
      {/* ── Behavior ── */}
      <SectionTitle>Appearance</SectionTitle>
      <div className="space-y-3">
        <FormSelect<Theme>
          label="Theme"
          value={settings.theme}
          options={THEME_OPTIONS}
          onChange={(v) => set("theme", v)}
        />
      </div>

      <SectionTitle>Behavior</SectionTitle>
      <div className="space-y-3">
        <FormSelect<DefaultListAction>
          label="Default List Action"
          value={settings.defaultListAction === "chat" ? "default" : settings.defaultListAction}
          options={[
            { value: "default", label: "Default" },
            { value: "call", label: "Call" },
          ]}
          onChange={(v) => set("defaultListAction", v)}
        />
        <FormSelect<TimeFormat>
          label="Time Format"
          value={settings.timeFormat}
          options={[
            { value: "24h", label: "24-hour" },
            { value: "12h", label: "12-hour" },
          ]}
          onChange={(v) => set("timeFormat", v)}
        />
        <Checkbox
          label="Show Date in History"
          checked={settings.historyShowDate}
          onChange={(v) => set("historyShowDate", v)}
          description="Display date separators and detailed dates in Call History"
        />
      </div>

      {/* ── Window ── */}
      <SectionTitle>Window</SectionTitle>
      <div className="space-y-3">
        <Checkbox
          label="Always on Top"
          checked={settings.alwaysOnTop}
          onChange={(v) => set("alwaysOnTop", v)}
          description="Keep window above other windows"
        />
        <Checkbox
          label="Start Minimized"
          checked={settings.startMinimized}
          onChange={(v) => set("startMinimized", v)}
          description="Start app minimized instead of focused"
        />
        <Checkbox
          label="Run at Startup"
          checked={settings.runAtStartup}
          onChange={(v) => set("runAtStartup", v)}
          description="Launch app automatically with system startup"
        />
      </div>

    </SettingsLayout>
  );
}
