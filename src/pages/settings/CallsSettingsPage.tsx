import { Keyboard, Phone, RotateCcw } from "lucide-react";
import { useState, type KeyboardEvent } from "react";
import {
    Checkbox,
    FormSelect,
    SectionTitle,
    SettingsLayout,
    SettingsLoading,
} from "../../components/settings/FormWidgets";
import { useSettingsForm } from "../../hooks/useSettingsForm";
import type {
    AnswerHotkey,
    DenyIncomingMode,
    DtmfMethod,
} from "../../types";
import {
  answerHotkeyFromKeyboardEvent,
  DEFAULT_ANSWER_HOTKEY,
  normalizeAnswerHotkey,
} from "../../utils/answerHotkey";

function AnswerHotkeyControl({
  value,
  disabled,
  onChange,
}: {
  value: AnswerHotkey;
  disabled: boolean;
  onChange: (value: AnswerHotkey) => void;
}) {
  const [capturing, setCapturing] = useState(false);
  const [captureMessage, setCaptureMessage] = useState("");
  const normalizedValue = normalizeAnswerHotkey(value);

  function handleKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (!capturing) return;

    event.preventDefault();
    event.stopPropagation();

    if (event.key === "Escape") {
      setCapturing(false);
      setCaptureMessage("Shortcut change cancelled.");
      return;
    }

    const nextHotkey = answerHotkeyFromKeyboardEvent(event.nativeEvent);
    if (!nextHotkey) {
      setCaptureMessage("Press one function key from F1 to F12, without modifiers.");
      return;
    }

    onChange(nextHotkey);
    setCapturing(false);
    setCaptureMessage(`${nextHotkey} selected. Save settings to apply it.`);
  }

  return (
    <div className="rounded-lg border border-surface-700/60 bg-surface-900/40 p-3">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <Keyboard className="h-4 w-4 shrink-0 text-primary-400" aria-hidden="true" />
            <span className="text-xs font-medium text-white sm:text-sm">Answer incoming call</span>
          </div>
          <p className="mt-1 text-[10px] leading-relaxed text-surface-500 sm:text-xs">
            Works while the main Calltrix window or incoming-call popup is focused.
          </p>
        </div>
        <kbd className="inline-flex min-w-10 shrink-0 items-center justify-center rounded-md border border-primary-500/40 bg-primary-500/10 px-2 py-1 font-mono text-xs font-semibold text-primary-200">
          {normalizedValue}
        </kbd>
      </div>

      <div className="mt-3 flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={disabled}
          data-answer-hotkey-capture={capturing ? "true" : undefined}
          onClick={() => {
            setCapturing(true);
            setCaptureMessage("Press F1–F12. Press Escape to cancel.");
          }}
          onBlur={() => {
            if (capturing) setCaptureMessage("Shortcut change cancelled.");
            setCapturing(false);
          }}
          onKeyDown={handleKeyDown}
          aria-pressed={capturing}
          className="rounded-md border border-primary-500/50 bg-primary-600/15 px-3 py-1.5 text-[10px] font-medium text-primary-200 transition-colors hover:bg-primary-500/25 disabled:cursor-not-allowed disabled:opacity-40 sm:text-xs"
        >
          {capturing ? "Press F1–F12…" : "Change shortcut"}
        </button>
        <button
          type="button"
          disabled={disabled || normalizedValue === DEFAULT_ANSWER_HOTKEY}
          onClick={() => {
            onChange(DEFAULT_ANSWER_HOTKEY);
            setCapturing(false);
            setCaptureMessage(`${DEFAULT_ANSWER_HOTKEY} restored. Save settings to apply it.`);
          }}
          className="inline-flex items-center gap-1.5 rounded-md border border-surface-700/60 bg-surface-800 px-3 py-1.5 text-[10px] font-medium text-surface-300 transition-colors hover:text-white disabled:cursor-not-allowed disabled:opacity-40 sm:text-xs"
        >
          <RotateCcw className="h-3 w-3" aria-hidden="true" />
          Reset to F2
        </button>
      </div>

      <p className="mt-2 min-h-[14px] text-[10px] text-surface-500" aria-live="polite">
        {captureMessage || "Available keys: F1–F12. Default: F2."}
      </p>
    </div>
  );
}

export function CallsSettingsPage() {
  const { settings, saving, dirty, saveStatus, saveError, set, handleSave } = useSettingsForm();

  if (!settings) return <SettingsLoading />;
  const supportedDtmfOptions: { value: DtmfMethod; label: string }[] = [
    { value: "auto", label: "Auto (SIP INFO in Windows alpha)" },
    { value: "sipInfo", label: "SIP INFO" },
  ];
  if (settings.dtmfMethod === "rfc2833" || settings.dtmfMethod === "inband") {
    supportedDtmfOptions.push({
      value: settings.dtmfMethod,
      label: `${settings.dtmfMethod === "rfc2833" ? "RFC 2833" : "In-band"} (unsupported legacy setting)`,
    });
  }

  return (
    <SettingsLayout
      title="Calls"
      icon={<Phone size={14} className="text-primary-400" />}
      saving={saving}
      dirty={dirty}
      saveStatus={saveStatus}
      saveError={saveError}
      onSave={handleSave}
    >
      {/* ── DTMF ── */}
      <SectionTitle>DTMF</SectionTitle>
      <div className="space-y-3">
        <FormSelect<DtmfMethod>
          label="DTMF Method"
          value={settings.dtmfMethod}
          options={supportedDtmfOptions}
          onChange={(v) => set("dtmfMethod", v)}
        />
      </div>

      {/* ── Auto Answer ── */}
      <SectionTitle>Auto Answer</SectionTitle>
      <div className="rounded-xl border border-warning-500/25 bg-warning-500/10 px-3 py-2.5 text-xs leading-relaxed text-warning-100">
        Unattended automatic answer is disabled in the public Windows alpha. Incoming calls must
        be answered manually.
      </div>

      {/* Keyboard shortcut */}
      <SectionTitle>Keyboard Shortcut</SectionTitle>
      <AnswerHotkeyControl
        value={settings.answerHotkey}
        disabled={saving}
        onChange={(value) => set("answerHotkey", value)}
      />

      <SectionTitle>Incoming Calls</SectionTitle>
      <div className="space-y-3">
        <FormSelect<DenyIncomingMode>
          label="Deny Incoming Calls"
          value={settings.denyIncoming}
          options={[
            { value: "no", label: "Disabled" },
            { value: "button", label: "Control Button" },
            { value: "always", label: "Always" },
          ]}
          onChange={(v) => set("denyIncoming", v)}
        />
        <Checkbox
          label="Do Not Disturb"
          checked={settings.doNotDisturb}
          onChange={(v) => set("doNotDisturb", v)}
          description="Reject all incoming calls silently"
        />
        <Checkbox
          label="Call Waiting"
          checked={settings.callWaiting}
          onChange={(v) => set("callWaiting", v)}
          description="Allow second incoming call while on a call"
        />
        <Checkbox
          label="Single Call Mode"
          checked={settings.singleCallMode}
          onChange={(v) => set("singleCallMode", v)}
          description="Only allow one active call at a time"
        />
      </div>
    </SettingsLayout>
  );
}
