import { ArrowLeft } from "lucide-react";
import type React from "react";
import { useId } from "react";
import { useNavigate } from "react-router-dom";

/* ─── Settings Page Layout ───────────────────────────────── */
export function SettingsLayout({
  title,
  icon,
  saving,
  dirty,
  saveStatus = "idle",
  saveError = null,
  onSave,
  children,
}: {
  title: string;
  icon: React.ReactNode;
  saving: boolean;
  dirty: boolean;
  saveStatus?: "idle" | "success" | "error";
  saveError?: string | null;
  onSave: () => void;
  children: React.ReactNode;
}) {
  const navigate = useNavigate();

  const handleCancel = () => {
    if (dirty) {
      const allowLeave = window.confirm("You have unsaved changes. Discard them?");
      if (!allowLeave) return;
    }
    navigate("/settings");
  };

  return (
    <div className="relative isolate z-[9999] flex flex-col h-full bg-surface-950">
      {/* Header */}
      <div className="flex items-center gap-2.5 h-10 sm:h-12 px-3 sm:px-4 md:px-6 border-b border-surface-800 shrink-0">
        <button
          onClick={handleCancel}
          className="p-1 sm:p-1.5 text-surface-400 hover:text-white rounded transition-colors"
        >
          <ArrowLeft className="w-4 h-4 sm:w-5 sm:h-5" />
        </button>
        {icon}
        <h2 className="text-xs sm:text-sm font-semibold text-white">{title}</h2>
      </div>

      {/* Content */}
      <div className="flex-1 overflow-y-auto px-3 py-3 sm:px-4 sm:py-4 md:px-6 space-y-4 sm:space-y-5">
        <div className="responsive-list">
          {children}
        </div>
      </div>

      {/* Footer — Save */}
      <div className="shrink-0 flex items-center justify-between gap-2 px-3 pt-2 pb-2.5 border-t border-surface-800 bg-surface-900/60">
        <div className="min-h-[16px] text-[10px] sm:text-xs">
          {saveStatus === "success" && !dirty && (
            <span className="text-emerald-400">Settings saved</span>
          )}
          {saveStatus === "error" && (
            <span className="text-danger-400 truncate block max-w-[170px] sm:max-w-[320px]" title={saveError ?? "Failed to save settings"}>
              {saveError ? `Save failed: ${saveError}` : "Failed to save settings"}
            </span>
          )}
        </div>
        <div className="flex items-center gap-2">
        <button
          onClick={handleCancel}
          className="px-4 py-1.5 sm:py-2 text-xs sm:text-sm text-surface-300 hover:text-white bg-surface-800 border border-surface-700/60 rounded transition-colors"
        >
          Cancel
        </button>
        <button
          onClick={onSave}
          disabled={saving || !dirty}
          className="px-4 py-1.5 sm:py-2 text-xs sm:text-sm text-white bg-primary-600 hover:bg-primary-500 disabled:opacity-40 rounded transition-all active:scale-[0.98]"
        >
          {saving ? "Saving..." : "Save"}
        </button>
        </div>
      </div>
    </div>
  );
}

/* ─── Section Divider ────────────────────────────────────── */
export function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <h3 className="text-[10px] sm:text-xs font-semibold text-surface-400 uppercase tracking-wider pt-1 pb-1 border-b border-surface-800/50 mb-2 sm:mb-3">
      {children}
    </h3>
  );
}

/* ─── Checkbox ───────────────────────────────────────────── */
export function Checkbox({
  label,
  checked,
  onChange,
  description,
  disabled,
}: {
  label: string;
  checked: boolean;
  onChange: (v: boolean) => void;
  description?: string;
  disabled?: boolean;
}) {
  return (
    <label
      className={`flex items-start gap-2.5 sm:gap-3 cursor-pointer ${disabled ? "opacity-40 pointer-events-none" : ""}`}
    >
      <span className="relative inline-flex items-center justify-center mt-0.5">
        <input
          type="checkbox"
          checked={checked}
          onChange={(e) => onChange(e.target.checked)}
          className="peer sr-only"
          disabled={disabled}
        />
        <span
          className="w-4 h-4 sm:w-5 sm:h-5 rounded-md border border-white/15 bg-surface-900/60 shadow-inner
                     transition-all duration-150 peer-focus:ring-2 peer-focus:ring-primary-500/50 peer-checked:bg-primary-500
                     peer-checked:border-primary-400/80 peer-hover:border-primary-400/60"
        >
          <span
            className="absolute inset-0 flex items-center justify-center opacity-0 peer-checked:opacity-100 transition-opacity text-[10px] text-white"
          >
            ✓
          </span>
        </span>
      </span>
      <div className="min-w-0">
        <span className="text-xs sm:text-sm text-white leading-tight">{label}</span>
        {description && (
          <span className="block text-[10px] sm:text-xs text-surface-500 leading-tight mt-0.5">
            {description}
          </span>
        )}
      </div>
    </label>
  );
}

/* ─── Select ─────────────────────────────────────────────── */
export function FormSelect<T extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: T;
  options: { value: T; label: string }[];
  onChange: (v: T) => void;
}) {
  const selectId = useId();
  return (
    <div>
      <label
        htmlFor={selectId}
        className="block text-[10px] sm:text-xs font-medium text-surface-400 mb-1 sm:mb-1.5"
      >
        {label}
      </label>
      <select
        id={selectId}
        value={value}
        onChange={(e) => onChange(e.target.value as T)}
        className="w-full bg-surface-850 border border-surface-700/60 text-white text-xs sm:text-sm rounded px-2 py-1.5 sm:px-3 sm:py-2
                   focus:outline-none focus:border-primary-500/60 transition-colors"
      >
        {options.map((opt) => (
          <option key={opt.value} value={opt.value}>
            {opt.label}
          </option>
        ))}
      </select>
    </div>
  );
}

/* ─── Number Input ───────────────────────────────────────── */
export function NumberInput({
  label,
  value,
  onChange,
  min = 0,
  max = 65535,
  className = "",
}: {
  label: string;
  value: number;
  onChange: (v: number) => void;
  min?: number;
  max?: number;
  className?: string;
}) {
  const inputId = useId();
  return (
    <div className={className}>
      <label
        htmlFor={inputId}
        className="block text-[10px] sm:text-xs font-medium text-surface-400 mb-1 sm:mb-1.5"
      >
        {label}
      </label>
      <input
        id={inputId}
        type="text"
        inputMode="numeric"
        autoComplete="off"
        spellCheck={false}
        value={String(value)}
        onChange={(e) => {
          const digitsOnly = e.target.value.replace(/[^\d]/g, "");
          const parsed = digitsOnly.length > 0 ? parseInt(digitsOnly, 10) : min;
          onChange(Math.max(min, Math.min(max, parsed)));
        }}
        className="w-full bg-surface-850 border border-surface-700/60 text-white text-xs sm:text-sm rounded px-2 py-1.5 sm:px-3 sm:py-2
                   focus:outline-none focus:border-primary-500/60 transition-colors"
      />
    </div>
  );
}

/* ─── Text Input ─────────────────────────────────────────── */
export function TextInput({
  label,
  value,
  onChange,
  placeholder = "",
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
}) {
  return (
    <div>
      <label className="block text-[10px] sm:text-xs font-medium text-surface-400 mb-1 sm:mb-1.5">
        {label}
      </label>
      <input
        type="text"
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        className="w-full bg-surface-850 border border-surface-700/60 text-white text-xs sm:text-sm rounded px-2 py-1.5 sm:px-3 sm:py-2
                   focus:outline-none focus:border-primary-500/60 transition-colors placeholder:text-surface-600"
      />
    </div>
  );
}

/* ─── Slider ─────────────────────────────────────────────── */
export function Slider({
  label,
  value,
  onChange,
  min = 0,
  max = 100,
  guidance,
}: {
  label: string;
  value: number;
  onChange: (v: number) => void;
  min?: number;
  max?: number;
  guidance?: {
    statusLabel: string;
    description: string;
    accentClassName: string;
    textClassName: string;
    badgeClassName: string;
    ariaValueText: string;
  };
}) {
  const inputId = useId();

  return (
    <div>
      <div className="flex justify-between items-center mb-1 sm:mb-1.5">
        <label
          htmlFor={inputId}
          className="text-[10px] sm:text-xs font-medium text-surface-400"
        >
          {label}
        </label>
        <span className="flex items-center gap-1.5">
          {guidance && (
            <span
              className={`rounded-full border px-1.5 py-0.5 text-[9px] font-medium ${guidance.badgeClassName}`}
              title={guidance.description}
            >
              {guidance.statusLabel}
            </span>
          )}
          <span
            className={`text-[10px] sm:text-xs ${guidance?.textClassName ?? "text-surface-300"}`}
          >
            {value}%
          </span>
        </span>
      </div>
      <input
        id={inputId}
        type="range"
        min={min}
        max={max}
        value={value}
        onChange={(e) => onChange(parseInt(e.target.value))}
        aria-valuetext={guidance?.ariaValueText}
        title={guidance?.description}
        className={`w-full h-1 sm:h-1.5 ${guidance?.accentClassName ?? "accent-primary-500"}`}
      />
      {guidance && (
        <p className="mt-1 text-[9px] leading-relaxed text-surface-500">
          {guidance.description}
        </p>
      )}
    </div>
  );
}

/* ─── Loading State ──────────────────────────────────────── */
export function SettingsLoading() {
  return (
    <div className="flex items-center justify-center h-full text-surface-400 text-xs sm:text-sm">
      Loading settings...
    </div>
  );
}
