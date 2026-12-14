import { FolderOpen, Mic } from "lucide-react";
import {
  Checkbox,
  SectionTitle,
  SettingsLayout,
  SettingsLoading,
} from "../../components/settings/FormWidgets";
import { useSettingsForm } from "../../hooks/useSettingsForm";
import { WINDOWS_ALPHA_CAPABILITIES } from "../../utils/productCapabilities";

export function RecordingSettingsPage() {
  const { settings, loadError, retryLoad } = useSettingsForm();

  if (!settings && !loadError) return <SettingsLoading />;

  const recordingAvailable = WINDOWS_ALPHA_CAPABILITIES.localCallRecording;

  return (
    <SettingsLayout
      title="Recording"
      icon={<Mic size={14} className="text-primary-400" />}
      saving={false}
      dirty={false}
      onSave={() => undefined}
    >
      <div
        role="status"
        className="rounded-lg border border-warning-500/30 bg-warning-500/10 px-3 py-2 text-[10px] leading-relaxed text-warning-200 sm:text-xs"
      >
        Local call recording is unavailable in this release. Calltrix does not
        capture calls or create new recording files. Saved preferences are
        preserved and shown here when they can be loaded.
      </div>

      {!settings ? (
        <div
          role="alert"
          className="rounded-lg border border-danger-500/30 bg-danger-500/10 px-3 py-2 text-[10px] leading-relaxed text-danger-200 sm:text-xs"
        >
          <p>Could not load saved recording preferences.</p>
          <button
            type="button"
            onClick={retryLoad}
            className="mt-2 rounded border border-danger-400/40 px-2.5 py-1 font-medium text-danger-100 transition-colors hover:bg-danger-500/20 focus:outline-none focus:ring-2 focus:ring-danger-400/60"
          >
            Retry
          </button>
        </div>
      ) : (
        <>
          <SectionTitle>Saved Recording Location</SectionTitle>
          <div className="flex items-center gap-1.5">
            <input
              type="text"
              value={settings.recordingPath}
              placeholder="Not configured"
              aria-label="Saved recording location"
              readOnly
              className="flex-1 rounded border border-surface-700/60 bg-surface-850 px-2 py-1.5 text-xs text-surface-300 focus:border-primary-500/60 focus:outline-none focus:ring-1 focus:ring-primary-500/40"
            />
            <button
              type="button"
              disabled={!recordingAvailable}
              aria-label="Choose recording folder"
              title="Folder selection is unavailable while local recording is disabled"
              className="rounded border border-surface-700/60 bg-surface-800 p-1.5 text-surface-500 disabled:cursor-not-allowed disabled:opacity-50"
            >
              <FolderOpen size={12} />
            </button>
          </div>

          <SectionTitle>Saved Recording Format</SectionTitle>
          <div className="flex items-center gap-6">
            <label className="flex items-center gap-2 text-surface-400">
              <input
                type="radio"
                name="recFormat"
                checked={settings.recordingFormat === "mp3"}
                aria-label="Saved recording format: MP3"
                disabled={!recordingAvailable}
                readOnly
                className="accent-primary-500"
              />
              <span className="text-xs">MP3</span>
            </label>
            <label className="flex items-center gap-2 text-surface-400">
              <input
                type="radio"
                name="recFormat"
                checked={settings.recordingFormat === "wav"}
                aria-label="Saved recording format: WAV"
                disabled={!recordingAvailable}
                readOnly
                className="accent-primary-500"
              />
              <span className="text-xs">WAV</span>
            </label>
          </div>

          <SectionTitle>Saved Options</SectionTitle>
          <Checkbox
            label={`Auto Recording: ${settings.autoRecording ? "On" : "Off"}`}
            checked={settings.autoRecording}
            onChange={() => undefined}
            disabled={!recordingAvailable}
            description={
              settings.autoRecording
                ? "This saved preference is inactive and preserved; calls are not recorded."
                : "This saved preference is preserved; calls are not recorded."
            }
          />
        </>
      )}
    </SettingsLayout>
  );
}
