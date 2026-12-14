import { Video } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
    Checkbox,
    FormSelect,
    NumberInput,
    SectionTitle,
    SettingsLayout,
    SettingsLoading,
} from "../../components/settings/FormWidgets";
import { useSettingsForm } from "../../hooks/useSettingsForm";

export function VideoSettingsPage() {
  const { settings, saving, dirty, saveStatus, saveError, set, handleSave } = useSettingsForm();
  const [cameras, setCameras] = useState<MediaDeviceInfo[]>([]);
  const [previewActive, setPreviewActive] = useState(false);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [loadingCameras, setLoadingCameras] = useState(false);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const streamRef = useRef<MediaStream | null>(null);

  const canUseMediaDevices =
    typeof navigator !== "undefined" &&
    !!navigator.mediaDevices &&
    typeof navigator.mediaDevices.enumerateDevices === "function" &&
    typeof navigator.mediaDevices.getUserMedia === "function";

  const cameraOptions = useMemo(
    () => [
      { value: "", label: "Default camera" },
      ...cameras.map((device, index) => ({
        value: device.deviceId,
        label: device.label || `Camera ${index + 1}`,
      })),
    ],
    [cameras],
  );

  const stopPreview = useCallback(() => {
    if (streamRef.current) {
      for (const track of streamRef.current.getTracks()) {
        track.stop();
      }
      streamRef.current = null;
    }
    if (videoRef.current) {
      videoRef.current.srcObject = null;
    }
    setPreviewActive(false);
  }, []);

  const refreshCameras = useCallback(async () => {
    if (!canUseMediaDevices) return;
    setLoadingCameras(true);
    try {
      const devices = await navigator.mediaDevices.enumerateDevices();
      setCameras(devices.filter((d) => d.kind === "videoinput"));
    } catch (err) {
      console.error("Failed to enumerate cameras:", err);
      setPreviewError("Cannot read camera list on this system.");
    } finally {
      setLoadingCameras(false);
    }
  }, [canUseMediaDevices]);

  const startPreview = async () => {
    if (!settings) return;
    if (!canUseMediaDevices) {
      setPreviewError("Camera preview is not supported in this runtime.");
      return;
    }

    setPreviewError(null);
    stopPreview();

    try {
      const constraints: MediaStreamConstraints = {
        audio: false,
        video: settings.videoCaptureDevice
          ? { deviceId: { exact: settings.videoCaptureDevice } }
          : true,
      };

      const stream = await navigator.mediaDevices.getUserMedia(constraints);
      streamRef.current = stream;

      if (videoRef.current) {
        videoRef.current.srcObject = stream;
        await videoRef.current.play();
      }

      setPreviewActive(true);
      await refreshCameras();
    } catch (err) {
      console.error("Failed to start camera preview:", err);
      setPreviewError("Cannot start camera preview. Check permissions or device availability.");
      stopPreview();
    }
  };

  useEffect(() => {
    refreshCameras().catch(() => {});
    return () => {
      stopPreview();
    };
  }, [refreshCameras, stopPreview]);

  if (!settings) return <SettingsLoading />;

  return (
    <SettingsLayout
      title="Video"
      icon={<Video size={14} className="text-primary-400" />}
      saving={saving}
      dirty={dirty}
      saveStatus={saveStatus}
      saveError={saveError}
      onSave={handleSave}
    >
      <SectionTitle>Camera</SectionTitle>
      <div className="space-y-3">
        <FormSelect
          label="Capture Device"
          value={settings.videoCaptureDevice}
          options={cameraOptions}
          onChange={(v) => set("videoCaptureDevice", v)}
        />
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => refreshCameras()}
            disabled={loadingCameras}
            className="px-3 py-1.5 text-[10px] sm:text-xs text-surface-300 hover:text-white bg-surface-800 border border-surface-700/60 rounded transition-colors disabled:opacity-50"
          >
            {loadingCameras ? "Refreshing..." : "Refresh Cameras"}
          </button>
          <button
            type="button"
            onClick={previewActive ? stopPreview : startPreview}
            className="px-3 py-1.5 text-[10px] sm:text-xs text-white bg-primary-600 hover:bg-primary-500 border border-primary-500/30 rounded transition-colors disabled:opacity-40"
          >
            {previewActive ? "Stop Preview" : "Start Preview"}
          </button>
        </div>
        <div className="card p-2 sm:p-3">
          <video
            ref={videoRef}
            autoPlay
            muted
            playsInline
            className="w-full aspect-video rounded-lg bg-surface-900 object-cover"
          />
        </div>
        {previewError && (
          <div className="text-[10px] sm:text-xs text-danger-400">{previewError}</div>
        )}
      </div>

      <SectionTitle>Codec Preferences</SectionTitle>
      <div className="space-y-3">
        <FormSelect
          label="Preferred Video Codec"
          value={settings.videoCodec || ""}
          options={[
            { value: "", label: "Default" },
            { value: "H264", label: "H.264" },
            { value: "H263", label: "H.263" },
            { value: "VP8", label: "VP8" },
            { value: "VP9", label: "VP9" },
          ]}
          onChange={(v) => set("videoCodec", v)}
        />
        <div className="grid grid-cols-2 gap-3">
          <Checkbox label="H.264" checked={settings.videoH264} onChange={(v) => set("videoH264", v)} />
          <Checkbox label="H.263" checked={settings.videoH263} onChange={(v) => set("videoH263", v)} />
          <Checkbox label="VP8" checked={settings.videoVp8} onChange={(v) => set("videoVp8", v)} />
          <Checkbox label="VP9" checked={settings.videoVp9} onChange={(v) => set("videoVp9", v)} />
        </div>
        <NumberInput
          label="Video Bitrate (kbps)"
          value={settings.videoBitrate}
          onChange={(v) => set("videoBitrate", v)}
          min={64}
          max={8192}
        />
        <div className="text-[10px] sm:text-xs text-surface-500">
          Configure camera, resolution and codec preferences for SIP video calls. Video can be toggled on/off during active calls.
        </div>
      </div>
    </SettingsLayout>
  );
}
