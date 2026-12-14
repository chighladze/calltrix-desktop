import { useCallback, useEffect, useRef, useState } from "react";
import { useAppStore } from "../store/appStore";
import type { AppSettings, AudioDevice } from "../types";
import { settingsApi } from "../utils/api";

export interface SettingsForm {
  settings: AppSettings | null;
  devices: AudioDevice[];
  saving: boolean;
  dirty: boolean;
  saveStatus: "idle" | "success" | "error";
  saveError: string | null;
  loadError: boolean;
  retryLoad: () => void;
  set: <K extends keyof AppSettings>(key: K, value: AppSettings[K]) => void;
  handleSave: () => Promise<void>;
}

export function useSettingsForm(loadDevices = false): SettingsForm {
  const setGlobalSettings = useAppStore((state) => state.setSettings);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [devices, setDevices] = useState<AudioDevice[]>([]);
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [saveStatus, setSaveStatus] = useState<"idle" | "success" | "error">("idle");
  const [saveError, setSaveError] = useState<string | null>(null);
  const [loadError, setLoadError] = useState(false);
  const [loadAttempt, setLoadAttempt] = useState(0);
  const dirtyKeys = useRef(new Set<keyof AppSettings>());
  const keyRevisions = useRef(new Map<keyof AppSettings, number>());
  const nextRevision = useRef(0);
  const saveInFlight = useRef(false);

  const retryLoad = useCallback(() => {
    setSettings(null);
    setLoadError(false);
    setLoadAttempt((attempt) => attempt + 1);
  }, []);

  useEffect(() => {
    let cancelled = false;
    setLoadError(false);

    (async () => {
      try {
        const promises: [Promise<AppSettings>, Promise<AudioDevice[]>?] = [
          settingsApi.get(),
        ];
        if (loadDevices) {
          promises.push(settingsApi.getAudioDevices());
        }
        const [s, d] = await Promise.all(promises);
        if (cancelled) return;
        setSettings(s);
        setGlobalSettings(s);
        if (d) setDevices(d);
      } catch {
        if (cancelled) return;
        console.error("Failed to load settings.");
        setLoadError(true);
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [loadAttempt, loadDevices, setGlobalSettings]);

  const set = <K extends keyof AppSettings>(key: K, value: AppSettings[K]) => {
    setSettings((prev) => (prev ? { ...prev, [key]: value } : prev));
    dirtyKeys.current.add(key);
    keyRevisions.current.set(key, ++nextRevision.current);
    if (saveStatus !== "idle") {
      setSaveStatus("idle");
      setSaveError(null);
    }
    setDirty(true);
  };

  const handleSave = async () => {
    if (!settings || saveInFlight.current || dirtyKeys.current.size === 0) return;

    const submittedKeys = [...dirtyKeys.current];
    const submittedRevisions = new Map(
      submittedKeys.map((key) => [key, keyRevisions.current.get(key)]),
    );
    const patch: Partial<AppSettings> = {};
    for (const key of submittedKeys) {
      Object.assign(patch, { [key]: settings[key] });
    }

    saveInFlight.current = true;
    setSaving(true);
    setSaveStatus("idle");
    setSaveError(null);
    try {
      const savedSettings = await settingsApi.patch(patch);

      for (const key of submittedKeys) {
        if (keyRevisions.current.get(key) === submittedRevisions.get(key)) {
          dirtyKeys.current.delete(key);
          keyRevisions.current.delete(key);
        }
      }

      setSettings((current) => {
        if (!current || dirtyKeys.current.size === 0) return savedSettings;

        const pendingPatch: Partial<AppSettings> = {};
        for (const key of dirtyKeys.current) {
          Object.assign(pendingPatch, { [key]: current[key] });
        }
        return { ...savedSettings, ...pendingPatch };
      });
      setGlobalSettings(savedSettings);
      const hasPendingChanges = dirtyKeys.current.size > 0;
      setDirty(hasPendingChanges);
      setSaveStatus(hasPendingChanges ? "idle" : "success");
    } catch (err) {
      console.error("Failed to save settings:", err);
      setSaveStatus("error");
      setSaveError(err instanceof Error ? err.message : String(err));
    } finally {
      saveInFlight.current = false;
      setSaving(false);
    }
  };

  return {
    settings,
    devices,
    saving,
    dirty,
    saveStatus,
    saveError,
    loadError,
    retryLoad,
    set,
    handleSave,
  };
}
