import { clsx } from "clsx";
import { Camera, CameraOff, Maximize2, Minimize2, User } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useAppStore } from "../store/appStore";

interface Props {
  localVideoEnabled: boolean;
  videoNegotiated: boolean;
  remoteOfferedVideo: boolean;
  videoCodec?: string | null;
  remoteName: string;
  remoteNumber: string;
}

export function VideoPanel({
  localVideoEnabled,
  videoNegotiated,
  remoteOfferedVideo,
  videoCodec,
  remoteName,
  remoteNumber,
}: Props) {
  const [localStream, setLocalStream] = useState<MediaStream | null>(null);
  const [cameraError, setCameraError] = useState<string | null>(null);
  const [pipMode, setPipMode] = useState(false);
  const localVideoRef = useRef<HTMLVideoElement | null>(null);
  const settings = useAppStore((s) => s.settings);

  const startCamera = useCallback(async () => {
    setCameraError(null);
    try {
      const constraints: MediaStreamConstraints = {
        audio: false,
        video: settings?.videoCaptureDevice
          ? { deviceId: { exact: settings.videoCaptureDevice } }
          : true,
      };
      const stream = await navigator.mediaDevices.getUserMedia(constraints);
      setLocalStream(stream);
    } catch {
      setCameraError("Camera unavailable");
    }
  }, [settings?.videoCaptureDevice]);

  const stopCamera = useCallback(() => {
    if (localStream) {
      for (const track of localStream.getTracks()) {
        track.stop();
      }
      setLocalStream(null);
    }
  }, [localStream]);

  // Start/stop camera based on local video state
  useEffect(() => {
    if (localVideoEnabled && !localStream) {
      startCamera();
    } else if (!localVideoEnabled && localStream) {
      stopCamera();
    }
  }, [localVideoEnabled, localStream, startCamera, stopCamera]);

  // Attach stream to video element
  useEffect(() => {
    if (localVideoRef.current && localStream) {
      localVideoRef.current.srcObject = localStream;
    }
  }, [localStream]);

  // Cleanup on unmount
  useEffect(() => {
    return () => {
      if (localStream) {
        for (const track of localStream.getTracks()) {
          track.stop();
        }
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const showRemoteArea = videoNegotiated || remoteOfferedVideo;

  return (
    <div className="relative w-full flex-1 min-h-0 flex flex-col">
      {/* Remote video area / call avatar */}
      <div className="flex-1 min-h-0 relative bg-surface-950 rounded-2xl overflow-hidden border border-white/5">
        {showRemoteArea ? (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-3">
            {/* Remote video placeholder - actual RTP video would render here */}
            <div className="w-20 h-20 rounded-2xl bg-surface-800/60 border border-white/10 flex items-center justify-center">
              <User className="w-10 h-10 text-surface-400" strokeWidth={1.2} />
            </div>
            <span className="text-sm text-surface-300 font-medium">
              {remoteName || remoteNumber}
            </span>
            {videoNegotiated ? (
              <div className="flex items-center gap-1.5 px-2.5 py-1 rounded-full bg-primary-500/10 border border-primary-500/20">
                <div className="w-1.5 h-1.5 rounded-full bg-primary-400 animate-pulse" />
                <span className="text-[10px] text-primary-300 font-medium">
                  Video {videoCodec || ""}
                </span>
              </div>
            ) : (
              <span className="text-[10px] text-surface-500">
                Waiting for remote video...
              </span>
            )}
          </div>
        ) : (
          <div className="absolute inset-0 flex items-center justify-center">
            <div className="flex flex-col items-center gap-2 opacity-30">
              <CameraOff className="w-8 h-8 text-surface-400" />
              <span className="text-xs text-surface-500">Audio only</span>
            </div>
          </div>
        )}

        {/* PiP toggle */}
        {localVideoEnabled && (
          <button
            onClick={() => setPipMode(!pipMode)}
            className="absolute top-2 right-2 z-30 p-1.5 rounded-lg bg-surface-900/70 border border-white/10 text-surface-300 hover:text-white hover:bg-surface-800 transition-colors"
          >
            {pipMode ? (
              <Maximize2 size={12} />
            ) : (
              <Minimize2 size={12} />
            )}
          </button>
        )}
      </div>

      {/* Local camera preview (PiP overlay) */}
      {localVideoEnabled && (
        <div
          className={clsx(
            "absolute z-20 rounded-xl overflow-hidden border shadow-2xl transition-all duration-300",
            pipMode
              ? "bottom-2 right-2 w-20 h-[60px] border-white/10"
              : "bottom-2 right-2 w-28 h-[84px] border-primary-500/30 shadow-[0_0_20px_rgba(99,102,241,0.15)]",
          )}
        >
          {localStream ? (
            <video
              ref={localVideoRef}
              autoPlay
              muted
              playsInline
              className="w-full h-full object-cover bg-surface-900 mirror"
              style={{ transform: "scaleX(-1)" }}
            />
          ) : cameraError ? (
            <div className="w-full h-full bg-surface-900 flex items-center justify-center">
              <CameraOff size={14} className="text-danger-400" />
            </div>
          ) : (
            <div className="w-full h-full bg-surface-900 flex items-center justify-center">
              <Camera size={14} className="text-surface-400 animate-pulse" />
            </div>
          )}

          {/* Camera indicator dot */}
          <div className="absolute top-1 left-1 w-2 h-2 rounded-full bg-success-500 shadow-[0_0_6px_rgba(34,197,94,0.6)]" />
        </div>
      )}
    </div>
  );
}
