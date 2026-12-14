import { AudioVolumeRail } from "./AudioVolumeRail";
import { DialerDialog } from "./DialerDialog";
import { audioDeviceStatus, audioQualityIssueLabels } from "../utils/audioDeviceStatus";
import { clsx } from "clsx";
import {
    Activity,
    ArrowRightLeft,
    Check,
    Circle,
    Copy,
    Hash,
    Mic,
    MicOff,
    NotebookPen,
    Pause,
    PhoneOff,
    Play,
    User,
    Users,
    Video,
    VideoOff,
    Volume2,
    VolumeX,
    X,
} from "lucide-react";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useAppStore } from "../store/appStore";
import { useCallStore } from "../store/callStore";
import type { ActiveCall, CallQualityDiagnostics } from "../types";
import { useVolumeSettings } from "../hooks/useVolumeSettings";
import { useIncomingCallActionUpdates } from "../hooks/useIncomingCallActionUpdates";
import { callApi, conferenceApi, notesApi } from "../utils/api";
import {
  getCallSpeakerMute,
} from "../utils/callMutePreference";
import { declineIncomingCall, hangupCall, setCallHeld, setCallMuted, setCallSpeakerMuted } from "../utils/outgoingCall";
import { answerIncomingCall } from "../utils/incomingCallAnswer";
import {
  reduceIncomingCallActionUpdate,
  type IncomingCallActionViewState,
} from "../utils/incomingCallActionChannel";
import { copyTextToClipboard } from "../utils/clipboard";
import { WINDOWS_ALPHA_CAPABILITIES } from "../utils/productCapabilities";
import {
  deriveCallQualityWindow,
  formatDbfs,
  formatLimiterActivity,
  formatRtpJitterMs,
  summarizeCallQuality,
  type CallQualityWindow,
} from "../utils/callQuality";
import {
  getMicrophoneVolumeGuidance,
  isRecommendedMicrophoneConfiguration,
} from "../utils/microphoneVolume";
import { AudioSideToggleButton } from "./AudioSideToggleButton";
import { AudioLevelMeter } from "./AudioLevelMeter";
import { DialPad } from "./DialPad";
import { MicrophoneResetButton } from "./MicrophoneResetButton";
import { TransferDialog } from "./TransferDialog";
import { VideoPanel } from "./VideoPanel";

interface Props {
  call: ActiveCall;
}

const PRODUCTION_VIDEO_ENABLED = WINDOWS_ALPHA_CAPABILITIES.videoCalls;
const PRODUCTION_CONFERENCE_ENABLED = WINDOWS_ALPHA_CAPABILITIES.conferenceCalls;
const PRODUCTION_TRANSFER_ENABLED = WINDOWS_ALPHA_CAPABILITIES.blindTransfer;
const PRODUCTION_ENCRYPTION_INDICATOR_ENABLED = false;

export function ActiveCallView({ call }: Props) {
  const [elapsed, setElapsed] = useState(0);
  const [showDtmf, setShowDtmf] = useState(false);
  const [showTransfer, setShowTransfer] = useState(false);
  const [showVolumes, setShowVolumes] = useState(false);
  const audioButtonRef = useRef<HTMLButtonElement>(null);
  const [showQuality, setShowQuality] = useState(false);
  const [qualityDiagnostics, setQualityDiagnostics] = useState<CallQualityDiagnostics | null>(null);
  const [qualityWindow, setQualityWindow] = useState<CallQualityWindow | null>(null);
  const callControlPending = useCallStore((state) => state.callControlPending);
  const callControlUnconfirmed = useCallStore((state) => state.callControlUnconfirmed);
  const hangupPending = useCallStore((state) => state.hangupPendingCallIds.includes(call.callId));
  const hangupUnconfirmed = useCallStore((state) => state.hangupUnconfirmedCallIds.includes(call.callId));
  const answerPending = useCallStore((state) => state.answerPendingCallIds.includes(call.callId));
  const answerUnconfirmed = useCallStore((state) => state.answerUnconfirmedCallIds.includes(call.callId));
  const holdBusy = callControlPending[call.callId + ":hold"] === true;
  const muteBusy = callControlPending[call.callId + ":mute"] === true;
  const speakerBusy = callControlPending[call.callId + ":speaker"] === true;
  const holdUnconfirmed = Object.prototype.hasOwnProperty.call(callControlUnconfirmed, call.callId + ":hold");
  const muteUnconfirmed = Object.prototype.hasOwnProperty.call(callControlUnconfirmed, call.callId + ":mute");
  const speakerUnconfirmed = Object.prototype.hasOwnProperty.call(callControlUnconfirmed, call.callId + ":speaker");
  const [sharedIncomingAction, setSharedIncomingAction] =
    useState<IncomingCallActionViewState | null>(null);
  const [conferenceBusy, setConferenceBusy] = useState(false);
  const [videoBusy, setVideoBusy] = useState(false);
  const [copiedNumber, setCopiedNumber] = useState(false);
  const [noteWindowBusy, setNoteWindowBusy] = useState(false);
  const [noteWindowError, setNoteWindowError] = useState<string | null>(null);
  const [speakerMuted, setSpeakerMuted] = useState(() => getCallSpeakerMute(call.callId));
  const {
    speakerVolume: spkVol,
    microphoneVolume: micVol,
    microphoneBoost: micBoost,
    saveError: volumeSaveError,
    changeSpeakerVolume,
    changeMicrophoneVolume,
    changeMicrophoneBoost,
    resetMicrophoneToRecommended,
  } = useVolumeSettings("in-call");
  const copyFeedbackTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const noteWindowBusyRef = useRef(false);
  const noteWindowRequestRef = useRef(0);
  const setConferenceState = useCallStore((s) => s.setConferenceState);
  const activeCalls = useCallStore((s) => s.activeCalls);
  const updateCallVideoState = useCallStore((s) => s.updateCallVideoState);
  const videoEnabled = useAppStore((s) => s.videoAvailable);
  const shouldPollQuality =
    call.state === "early" || call.state === "connected" || call.state === "onHold";

  const eligibleConferenceCalls = activeCalls.filter(
    (active) => active.state === "connected" || active.state === "onHold",
  );
  const canCreateConference = eligibleConferenceCalls.length >= 2;
  const conferenceActive = canCreateConference && eligibleConferenceCalls.every((active) => active.inConference);

  const incomingSetup = call.direction === "incoming" && (call.state === "ringing" || call.state === "connecting");
  useIncomingCallActionUpdates((update) => {
    if (!incomingSetup || update.callId !== call.callId || update.action !== "answer") return;
    setSharedIncomingAction((current) => reduceIncomingCallActionUpdate(current, update));
  });

  const answerResultUnconfirmed = incomingSetup && (answerUnconfirmed || sharedIncomingAction?.unconfirmed === true);
  const answerBusy = incomingSetup && !answerResultUnconfirmed && (answerPending || sharedIncomingAction?.pending === true);
  const showIncomingAnswerAction = answerBusy || answerResultUnconfirmed;
  const hasUnconfirmedControl =
    hangupUnconfirmed || holdUnconfirmed || muteUnconfirmed || speakerUnconfirmed;

  useEffect(() => {
    setSpeakerMuted(getCallSpeakerMute(call.callId));
  }, [call.callId, speakerBusy]);

  useEffect(() => {
    noteWindowRequestRef.current += 1;
    noteWindowBusyRef.current = false;
    setNoteWindowBusy(false);
    setNoteWindowError(null);

    return () => {
      noteWindowRequestRef.current += 1;
      noteWindowBusyRef.current = false;
    };
  }, [call.callId]);

  useEffect(() => {
    setCopiedNumber(false);
  }, [call.remoteNumber]);

  useEffect(() => {
    return () => {
      if (copyFeedbackTimer.current) {
        clearTimeout(copyFeedbackTimer.current);
      }
    };
  }, []);

  const handleConference = useCallback(async () => {
    if (!canCreateConference || conferenceBusy) return;

    const callsToAdd = eligibleConferenceCalls.filter((active) => !active.inConference);
    if (callsToAdd.length === 0) return;

    setConferenceBusy(true);
    try {
      const confId = await conferenceApi.create();
      for (const active of callsToAdd) {
        await conferenceApi.addCall(confId, active.callId);
        setConferenceState(active.callId, true);
      }
    } catch (err) {
      console.error("Conference creation failed:", err);
    } finally {
      setConferenceBusy(false);
    }
  }, [canCreateConference, conferenceBusy, eligibleConferenceCalls, setConferenceState]);

  const handleToggleCallMute = useCallback(async () => {
    await setCallMuted(call.callId, !call.isMuted);
  }, [call.callId, call.isMuted]);

  const handleToggleSpeakerMute = useCallback(async () => {
    await setCallSpeakerMuted(call.callId, !getCallSpeakerMute(call.callId));
    setSpeakerMuted(getCallSpeakerMute(call.callId));
  }, [call.callId]);

  const handleCopyRemoteNumber = useCallback(async () => {
    const copied = await copyTextToClipboard(call.remoteNumber);
    if (!copied) {
      return;
    }

    setCopiedNumber(true);
    if (copyFeedbackTimer.current) {
      clearTimeout(copyFeedbackTimer.current);
    }
    copyFeedbackTimer.current = setTimeout(() => {
      setCopiedNumber(false);
      copyFeedbackTimer.current = null;
    }, 1500);
  }, [call.remoteNumber]);

  const handleOpenCallNote = useCallback(async () => {
    if (noteWindowBusyRef.current) return;
    const request = ++noteWindowRequestRef.current;
    noteWindowBusyRef.current = true;
    setNoteWindowBusy(true);
    try {
      await notesApi.openWindow({
        accountId: call.accountId || null,
        subjectName: call.remoteName.trim() || null,
        subjectNumber: call.remoteNumber.trim() || null,
      });
      if (request === noteWindowRequestRef.current) {
        setNoteWindowError(null);
      }
    } catch {
      if (request === noteWindowRequestRef.current) {
        setNoteWindowError("Could not open Notes. Your call is not affected.");
      }
    } finally {
      if (request === noteWindowRequestRef.current) {
        noteWindowBusyRef.current = false;
        setNoteWindowBusy(false);
      }
    }
  }, [call.accountId, call.remoteName, call.remoteNumber]);

  // Timer — starts counting from connectedAt when call is connected
  useEffect(() => {
    if (call.state !== "connected" && call.state !== "onHold") {
      return;
    }
    // Calculate initial elapsed from connectedAt
    if (call.connectedAt) {
      const start = new Date(call.connectedAt).getTime();
      setElapsed(Math.floor((Date.now() - start) / 1000));
    }
    const interval = setInterval(() => {
      if (call.connectedAt) {
        const start = new Date(call.connectedAt).getTime();
        setElapsed(Math.floor((Date.now() - start) / 1000));
      } else {
        setElapsed((e) => e + 1);
      }
    }, 1000);
    return () => clearInterval(interval);
  }, [call.state, call.connectedAt]);

  useEffect(() => {
    if (!shouldPollQuality) {
      setQualityDiagnostics(null);
      setQualityWindow(null);
      return;
    }

    let cancelled = false;
    let requestInFlight = false;
    let previousSnapshot: CallQualityDiagnostics | null = null;
    const loadQuality = async () => {
      if (requestInFlight) return;
      requestInFlight = true;
      try {
        const snapshots = await callApi.getQualityDiagnostics();
        if (cancelled) return;
        const snapshot =
          snapshots.find((candidate) => candidate.callId === call.callId) ?? null;
        setQualityDiagnostics(snapshot);
        setQualityWindow(
          snapshot && previousSnapshot
            ? deriveCallQualityWindow(previousSnapshot, snapshot)
            : null,
        );
        previousSnapshot = snapshot;
      } catch (err) {
        void err;
        if (!cancelled) {
          setQualityDiagnostics(null);
          setQualityWindow(null);
          previousSnapshot = null;
        }
      } finally {
        requestInFlight = false;
      }
    };

    void loadQuality();
    const interval = window.setInterval(() => {
      void loadQuality();
    }, 2000);

    return () => {
      cancelled = true;
      window.clearInterval(interval);
    };
  }, [call.callId, shouldPollQuality]);

  // Standard time format: "0:05", "1:23", "1:05:23"
  const formatTime = (secs: number) => {
    const h = Math.floor(secs / 3600);
    const m = Math.floor((secs % 3600) / 60);
    const s = secs % 60;
    if (h > 0) {
      return `${h}:${m.toString().padStart(2, "0")}:${s.toString().padStart(2, "0")}`;
    }
    return `${m}:${s.toString().padStart(2, "0")}`;
  };

  const stateLabel: Record<string, string> = {
    dialing: "Dialing...",
    ringing: "Ringing...",
    early: "Connecting...",
    connecting: "Connecting...",
    connected: formatTime(elapsed),
    onHold: `Hold ${formatTime(elapsed)}`,
    transferring: "Transferring...",
    disconnected: "Call Ended",
  };

  const callControlsEnabled = call.state === "connected" || call.state === "onHold";

  useEffect(() => {
    if (!callControlsEnabled) setShowTransfer(false);
  }, [callControlsEnabled]);
  const isDisconnected = call.state === "disconnected";
  const hideConnectedIndicator = showDtmf || showTransfer;

  const isIncomingRinging = call.direction === "incoming" && call.state === "ringing";
  const canCopyRemoteNumber = call.remoteNumber.trim().length > 0;

  // Hide the call view in the main application for incoming calls that are still ringing.
  // The separate IncomingCallWindow will handle displaying the ringing UI.
  if (isIncomingRinging) {
    return null;
  }

  const hasActiveVideo =
    PRODUCTION_VIDEO_ENABLED && call.localVideoEnabled && (call.videoNegotiated || call.remoteOfferedVideo);
  const qualitySummary = summarizeCallQuality(
    qualityDiagnostics,
    qualityWindow ?? undefined,
  );
  const microphoneGuidance = getMicrophoneVolumeGuidance(micVol, micBoost);
  const microphoneIsRecommended = isRecommendedMicrophoneConfiguration(
    micVol,
    micBoost,
  );

  return (
    <div className="relative h-full min-h-0">
    <div className="active-call-view flex h-full min-h-0 flex-col items-center justify-between gap-2 overflow-x-hidden overflow-y-auto px-3 py-3 relative motion-safe:animate-fade-in [&>*]:shrink-0">

      {/* Video call layout */}
      {hasActiveVideo && callControlsEnabled ? (
        <>
          {/* Compact caller info for video calls */}
          <div className="w-full flex items-center gap-3 mb-2">
            <div className="flex-1 min-w-0">
              <h2 className="text-sm font-semibold text-white truncate">
                {call.remoteName || call.remoteNumber}
              </h2>
              <p className={clsx(
                "text-xs font-medium tabular-nums",
                call.state === "connected" ? "text-accent-300" :
                call.state === "onHold" ? "text-warning-400" :
                "text-surface-400",
              )}>
                {stateLabel[call.state] || call.state}
              </p>
            </div>
            {PRODUCTION_ENCRYPTION_INDICATOR_ENABLED && call.isEncrypted && (
              <span className="text-[10px] text-success-400 bg-success-500/10 px-1.5 py-0.5 rounded-full border border-success-500/20">
                🔒
              </span>
            )}
          </div>

          {/* Video panel fills available space */}
          <VideoPanel
            localVideoEnabled={call.localVideoEnabled}
            videoNegotiated={call.videoNegotiated}
            remoteOfferedVideo={call.remoteOfferedVideo}
            videoCodec={call.videoCodec}
            remoteName={call.remoteName}
            remoteNumber={call.remoteNumber}
          />
        </>
      ) : (
        <>
      {/* Standard audio call layout */}
      <div className="active-call-caller flex w-full min-w-0 flex-col items-center gap-1 mt-1">
        {/* Avatar with Magical Aura */}
        <div className="active-call-avatar-wrap relative mt-2 mb-2">
          <div className={clsx(
            "absolute inset-0 rounded-full blur-2xl opacity-50 mix-blend-screen transition-all duration-1000",
            call.state === "connected" ? "bg-accent-500 scale-[1.5]" :
            call.state === "onHold" ? "bg-warning-500 scale-[1.2]" :
            call.state === "disconnected" ? "bg-danger-500 scale-[1.1] opacity-20" :
            "bg-primary-500 scale-[1.5] animate-pulse"
          )} />
          
          <div className="active-call-avatar relative w-20 h-20 sm:w-24 sm:h-24 rounded-3xl bg-surface-900/40 backdrop-blur-xl border border-white/10 flex items-center justify-center text-white shadow-[0_32px_64px_-16px_rgba(0,0,0,0.6)] z-10 overflow-hidden">
            <div className="absolute inset-0 bg-gradient-to-tr from-primary-500/10 to-accent-500/10 opacity-30" />
            <User className="active-call-avatar-icon w-10 h-10 sm:w-12 sm:h-12 text-white/80" strokeWidth={1.2} />
          </div>

          {call.state === "connected" && !hideConnectedIndicator && (
            <div className="absolute -bottom-1 -right-1 w-5 h-5 bg-success-500 rounded-full border-[3px] border-surface-950 z-20" />
          )}
        </div>

        <div className="active-call-identity mt-2 sm:mt-3 flex w-full max-w-[280px] items-center justify-center gap-2">
          <h1 className="active-call-title min-w-0 text-center text-xl sm:text-2xl md:text-3xl font-light leading-tight text-white tracking-wide drop-shadow-md break-words [overflow-wrap:anywhere]">
            {call.remoteName || call.remoteNumber}
          </h1>
          {!call.remoteName && canCopyRemoteNumber && (
            <CopyNumberButton copied={copiedNumber} onClick={handleCopyRemoteNumber} />
          )}
        </div>
        {call.remoteName && (
          <div className="active-call-number mt-1 flex w-full max-w-[280px] items-center justify-center gap-1.5">
            <p className="min-w-0 text-center text-sm sm:text-base text-surface-300 font-medium tracking-widest uppercase opacity-80 break-all">{call.remoteNumber}</p>
            {canCopyRemoteNumber && (
              <CopyNumberButton copied={copiedNumber} onClick={handleCopyRemoteNumber} compact />
            )}
          </div>
        )}
        <div className="active-call-status w-full mt-2 min-h-[1.75rem] flex items-center justify-center">
          <p
            className={clsx(
              "w-full text-center text-base sm:text-lg font-medium leading-tight tabular-nums",
              call.state === "connected" ? "text-accent-300 drop-shadow-[0_0_8px_rgba(232,184,48,0.5)]" :
              call.state === "onHold" ? "text-warning-400" :
              "text-surface-400",
            )}
          >
            {stateLabel[call.state] || call.state}
          </p>
        </div>
        {PRODUCTION_ENCRYPTION_INDICATOR_ENABLED && call.isEncrypted && (
          <span className="text-xs text-success-400 flex items-center gap-1 mt-1 bg-success-500/10 px-2 py-0.5 rounded-full border border-success-500/20">
            🔒 Encrypted
          </span>
        )}
        {PRODUCTION_VIDEO_ENABLED && call.localVideoEnabled && (call.videoNegotiated || call.remoteOfferedVideo) && (
          <span
            className={clsx(
              "text-xs mt-1 px-2 py-0.5 rounded-full border flex items-center gap-1",
              call.videoNegotiated
                ? "text-primary-300 bg-primary-500/10 border-primary-500/30"
                : "text-warning-300 bg-warning-500/10 border-warning-500/30",
            )}
          >
            <Video size={10} />
            {call.videoNegotiated
              ? `Video${call.videoCodec ? ` · ${call.videoCodec}` : ""}`
              : "Remote offered video"}
          </span>
        )}

      </div>
        </>
      )}

      {/* In-call controls */}
      {!isIncomingRinging && !showIncomingAnswerAction && !isDisconnected && (
      <div className="active-call-actions w-full max-w-[320px] mx-auto mb-2 sm:mb-4 flex flex-col gap-2">
        <div className="grid w-full grid-cols-3 gap-3">
          {PRODUCTION_VIDEO_ENABLED && <CallActionButton
            icon={call.localVideoEnabled ? <Video className="w-5 h-5" /> : <VideoOff className="w-5 h-5" />}
            label={call.localVideoEnabled ? "Cam Off" : "Video"}
            active={call.localVideoEnabled}
            activeColor="primary"
            disabled={!PRODUCTION_VIDEO_ENABLED || !callControlsEnabled || videoBusy || !videoEnabled}
            unavailableReason={
              PRODUCTION_VIDEO_ENABLED ? undefined : "Not available in this release"
            }
            onClick={async () => {
              if (videoBusy) return;
              setVideoBusy(true);
              const newEnabled = !call.localVideoEnabled;
              updateCallVideoState(call.callId, { localVideoEnabled: newEnabled });
              try {
                await callApi.toggleVideo(call.callId, newEnabled);
              } catch (err) {
                updateCallVideoState(call.callId, { localVideoEnabled: !newEnabled });
                console.error("Video toggle failed:", err);
              } finally {
                setTimeout(() => setVideoBusy(false), 500);
              }
            }}
          />}
        <CallActionButton
          icon={call.isOnHold ? <Play className="w-5 h-5" /> : <Pause className="w-5 h-5" />}
          label={call.isOnHold ? "Resume" : "Hold"}
          active={call.isOnHold}
          activeColor="warning"
          disabled={!callControlsEnabled || holdBusy || holdUnconfirmed}
          ariaBusy={holdBusy}
          statusReason={holdUnconfirmed ? "Hold result unconfirmed; waiting for call state" : undefined}
          onClick={() => void setCallHeld(call.callId, !call.isOnHold)}
        />
        <CallActionButton
          icon={<Hash className="w-5 h-5" />}
          label="DTMF"
          active={showDtmf}
          activeColor="accent"
          disabled={!callControlsEnabled}
          onClick={() => setShowDtmf(!showDtmf)}
        />
        {PRODUCTION_CONFERENCE_ENABLED && (
          <CallActionButton
            icon={<Users className="w-5 h-5" />}
            label="Conf"
            active={conferenceActive}
            activeColor="primary"
            disabled={!callControlsEnabled || !canCreateConference || conferenceBusy}
            onClick={handleConference}
          />
        )}
          <CallActionButton
            icon={<ArrowRightLeft className="w-5 h-5" />}
            label="Transfer"
            active={showTransfer}
            activeColor="primary"
            disabled={!PRODUCTION_TRANSFER_ENABLED || !callControlsEnabled}
            unavailableReason={
              PRODUCTION_TRANSFER_ENABLED ? undefined : "Not available in this release"
            }
            onClick={() => setShowTransfer(!showTransfer)}
          />
        </div>
      </div>
      )}

      {showIncomingAnswerAction ? (
        <div className="flex flex-col items-center gap-3 mb-4 sm:mb-6">
          {answerResultUnconfirmed && (
            <p role="status" className="text-center text-xs text-warning-300">
              Answer result unconfirmed. Waiting for the current call state.
            </p>
          )}
          <div className="flex items-center gap-6 sm:gap-10">
          {/* Answer glowing magic button */}
          <button
            type="button"
            onClick={() => void answerIncomingCall(call.callId).catch(() => {})}
            disabled={answerBusy || answerResultUnconfirmed}
            aria-busy={answerBusy}
            aria-label={answerResultUnconfirmed ? "Answer result unconfirmed; waiting for call state" : "Answer"}
            className="group relative w-32 h-14 sm:w-40 sm:h-16 rounded-2xl flex items-center justify-center text-white
                       bg-success-500 hover:bg-success-400 shadow-[0_8px_32px_-8px_rgba(34,197,94,0.5)]
                       transition-all duration-300 hover:scale-[1.02] active:scale-95 z-10 disabled:cursor-wait disabled:opacity-60"
            title={answerResultUnconfirmed ? "Answer result unconfirmed; waiting for call state" : answerBusy ? "Answering..." : "Answer"}
          >
            <span className="absolute inset-0 rounded-2xl animate-pulse bg-success-500/20 pointer-events-none z-0" />
            <div className="flex items-center gap-3">
              <PhoneOff className="w-6 h-6 sm:w-7 sm:h-7 rotate-[135deg] drop-shadow-md z-10" strokeWidth={2.5} />
              <span className="font-semibold tracking-wide">
                {answerResultUnconfirmed ? "Unconfirmed" : answerBusy ? "Answering..." : "Answer"}
              </span>
            </div>
          </button>
          
          <button
            onClick={() => void declineIncomingCall(call.callId)}
            disabled={answerBusy || answerResultUnconfirmed || hangupPending || hangupUnconfirmed}
            aria-busy={hangupPending}
            className="w-14 h-14 sm:w-16 sm:h-16 rounded-2xl flex items-center justify-center text-white
                       bg-surface-800/80 hover:bg-danger-600 backdrop-blur-md border border-white/10
                       transition-all duration-300 hover:border-danger-500 hover:shadow-[0_8px_24px_-8px_rgba(220,38,38,0.4)]
                       active:scale-95"
            title={hangupUnconfirmed ? "Decline result unconfirmed; waiting for call state" : "Decline"}
          >
            <PhoneOff className="w-6 h-6 sm:w-7 sm:h-7" strokeWidth={2.5} />
          </button>
          </div>
        </div>
      ) : !isDisconnected ? (
        <>
          <div className="active-call-utilities w-full flex justify-center gap-2 mb-3">
            <button
              type="button"
              onClick={() => void handleOpenCallNote()}
              disabled={noteWindowBusy}
              aria-busy={noteWindowBusy}
              aria-label="Create a note linked to this call"
              className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-accent-500/25 bg-accent-500/10 text-accent-200 shadow-[0_10px_24px_-16px_rgba(0,0,0,0.5)] transition-all hover:bg-accent-500/20 hover:text-accent-100 focus:outline-none focus:ring-2 focus:ring-accent-400/50 disabled:opacity-50"
              title="Create a note linked to this call"
            >
              {noteWindowBusy ? (
                <Circle size={14} className="animate-pulse fill-current" />
              ) : (
                <NotebookPen size={14} />
              )}
            </button>
            <button
              type="button"
              ref={audioButtonRef}
              onClick={() => setShowVolumes(true)}
              aria-label="Audio levels"
              title="Audio levels"
              className="inline-flex h-8 w-8 items-center justify-center rounded-lg bg-surface-900/70 border border-white/10 text-surface-200 hover:text-white hover:bg-surface-800/80 transition-all shadow-[0_10px_24px_-16px_rgba(0,0,0,0.5)]"
            >
              <Volume2 size={14} />
            </button>
            {shouldPollQuality && (
              <button
                type="button"
                onClick={() => setShowQuality(true)}
                aria-label={`RTP quality and jitter: ${qualitySummary.label}`}
                className={clsx(
                  "inline-flex h-8 w-8 items-center justify-center rounded-lg border transition-all shadow-[0_10px_24px_-16px_rgba(0,0,0,0.5)]",
                  qualitySummary.className,
                )}
                title={`RTP quality and jitter: ${qualitySummary.label}. ${qualitySummary.title}`}
              >
                <Activity size={14} />
              </button>
            )}
          </div>
          {noteWindowError && (
            <p
              role="alert"
              className="-mt-1 mb-2 text-center text-[10px] text-danger-300"
            >
              {noteWindowError}
            </p>
          )}

          {call.state !== "disconnected" && (
            <div className="flex flex-col items-center gap-2 mb-4 sm:mb-6">
            {hasUnconfirmedControl && (
              <p role="status" className="text-center text-xs text-warning-300">
                Call action result unconfirmed. Waiting for the current call state.
              </p>
            )}
            <div className="active-call-hangup-row flex w-full max-w-[296px] min-w-0 items-center justify-center gap-2">
              <AudioSideToggleButton
                active={speakerMuted}
                activeIcon={<VolumeX className="h-5 w-5" strokeWidth={2.3} />}
                ariaLabel={speakerUnconfirmed ? "Speaker result unconfirmed; waiting for call state" : speakerMuted ? "Speaker muted" : "Speaker on"}
                ariaBusy={speakerBusy}
                inactiveIcon={<Volume2 className="h-5 w-5" strokeWidth={2.1} />}
                onClick={handleToggleSpeakerMute}
                disabled={!callControlsEnabled || speakerBusy || speakerUnconfirmed}
                title={speakerUnconfirmed ? "Speaker result unconfirmed; waiting for call state" : undefined}
                tone="warning"
              />
              <button
                type="button"
                aria-label={hangupUnconfirmed ? "Hang up result unconfirmed; waiting for call state" : "Hang up"}
                title={hangupUnconfirmed ? "Hang up result unconfirmed; waiting for call state" : hangupPending ? "Ending call..." : "Hang up"}
                disabled={hangupPending || hangupUnconfirmed}
                aria-busy={hangupPending}
                onClick={() => void hangupCall(call.callId)}
                className={clsx(
                  "active-call-hangup-button h-12 min-w-0 max-w-[184px] flex-1 rounded-xl px-2 inline-flex items-center justify-center gap-2 border backdrop-blur-md",
                  "transition-all duration-300 active:scale-95 disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-danger-300",
                  "bg-danger-500/10 text-danger-300 border-danger-500/70 shadow-[0_0_0_1px_rgba(220,38,38,0.15),0_0_22px_rgba(220,38,38,0.28)] hover:bg-danger-500/20 hover:text-danger-200 hover:shadow-[0_0_0_1px_rgba(220,38,38,0.25),0_0_28px_rgba(220,38,38,0.38)]",
                )}
              >
                <div className="inline-flex items-center justify-center leading-none">
                  <PhoneOff className="w-5 h-5" strokeWidth={2.4} />
                </div>
                <span className="text-sm font-semibold">{hangupUnconfirmed ? "Unconfirmed" : hangupPending ? "Ending…" : "End"}</span>
              </button>
              <AudioSideToggleButton
                active={call.isMuted}
                activeIcon={<MicOff className="h-5 w-5" strokeWidth={2.3} />}
                ariaLabel={muteUnconfirmed ? "Microphone result unconfirmed; waiting for call state" : call.isMuted ? "Microphone muted" : "Microphone on"}
                ariaBusy={muteBusy}
                inactiveIcon={<Mic className="h-5 w-5" strokeWidth={2.1} />}
                onClick={handleToggleCallMute}
                disabled={!callControlsEnabled || muteBusy || muteUnconfirmed}
                title={muteUnconfirmed ? "Microphone result unconfirmed; waiting for call state" : undefined}
                tone="danger"
              />
            </div>
            </div>
          )}
        </>
      ) : null}
    </div>
      {/* Transfer dialog overlay */}
      {PRODUCTION_TRANSFER_ENABLED && callControlsEnabled && showTransfer && (
        <TransferDialog
          callId={call.callId}
          onClose={() => setShowTransfer(false)}
        />
      )}

      {/* DTMF pad overlay */}
      {showDtmf && (
        <DialerDialog title="DTMF Tones" onClose={() => setShowDtmf(false)}>
          <DialPad callId={call.callId} />
          <button type="button" onClick={() => setShowDtmf(false)}
            className="mt-3 w-full rounded-lg bg-surface-800 px-4 py-2 text-xs text-surface-300 hover:bg-surface-700 hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80">
            Back to call
          </button>
        </DialerDialog>
      )}

      {/* Volume modal */}
      {showVolumes && (
        <DialerDialog title="Audio Levels" onClose={() => setShowVolumes(false)} returnFocusRef={audioButtonRef}>
          <div className="space-y-3">
            <div className="space-y-2.5">
              <div>
                <div className="flex items-center gap-1.5 mb-1">
                  <Volume2 size={11} className="text-surface-400 shrink-0" />
                  <span className="text-[10px] text-surface-400 font-medium">Speaker</span>
                  <span className="text-[10px] text-surface-400 ml-auto tabular-nums">{spkVol}%</span>
                </div>
                <AudioVolumeRail orientation="horizontal" size="compact" ariaLabel="Speaker volume" title="Speaker volume" tone="speaker" value={spkVol} onChange={changeSpeakerVolume} />
              </div>

              <div>
                <div className="flex items-center gap-1.5 mb-1">
                  <Mic size={11} className="text-surface-400 shrink-0" />
                  <span className="text-[10px] text-surface-400 font-medium">Microphone</span>
                  <span className="ml-auto flex items-center gap-1.5">
                    <span
                      className={clsx(
                        "rounded-full border px-1.5 py-0.5 text-[9px] font-medium",
                        microphoneGuidance.badgeClassName,
                      )}
                      title={microphoneGuidance.description}
                    >
                      {microphoneGuidance.statusLabel}
                    </span>
                    <span
                      className={clsx(
                        "text-[10px] tabular-nums",
                        microphoneGuidance.textClassName,
                      )}
                    >
                      {micVol}%
                    </span>
                  </span>
                </div>
                <AudioVolumeRail orientation="horizontal" size="compact" ariaLabel="Microphone volume" title="Microphone volume" tone={microphoneGuidance.tone} value={micVol} onChange={changeMicrophoneVolume} />
              </div>

              <label className="flex items-center justify-between gap-3 rounded-lg border border-white/10 bg-white/[0.03] px-2.5 py-2">
                <span className="flex items-center gap-1.5 text-[10px] text-surface-300 font-medium">
                  <Mic size={11} className="text-surface-400 shrink-0" />
                  Mic Boost
                </span>
                <input
                  type="checkbox"
                  checked={micBoost}
                  onChange={(e) => {
                    const value = e.target.checked;
                    changeMicrophoneBoost(value);
                  }}
                  className="h-4 w-4 accent-accent-500"
                />
              </label>
              <div className="flex justify-end">
                <MicrophoneResetButton
                  compact
                  isRecommended={microphoneIsRecommended}
                  onClick={resetMicrophoneToRecommended}
                />
              </div>
              {volumeSaveError && (
                <p
                  role="alert"
                  aria-live="assertive"
                  className="rounded-lg border border-danger-500/30 bg-danger-500/10 px-2 py-1.5 text-[9px] leading-relaxed text-danger-200"
                >
                  {volumeSaveError}
                </p>
              )}
            </div>

            {/* Real-time level meters */}
            {callControlsEnabled && <AudioLevelMeter type="speaker" />}
            {callControlsEnabled && <AudioLevelMeter type="mic" />}
          </div>
        </DialerDialog>
      )}

      {/* Quality diagnostics modal */}
      {showQuality && (
        <QualityDiagnosticsModal
          diagnostics={qualityDiagnostics}
          recent={qualityWindow}
          onClose={() => setShowQuality(false)}
        />
      )}

    </div>
  );
}

function CopyNumberButton({
  copied,
  compact = false,
  onClick,
}: {
  copied: boolean;
  compact?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={clsx(
        "inline-flex shrink-0 items-center justify-center rounded-lg border transition-all duration-200",
        compact ? "h-7 w-7" : "h-8 w-8",
        copied
          ? "border-success-400/60 bg-success-500/15 text-success-300"
          : "border-white/10 bg-white/5 text-surface-400 hover:border-primary-300/60 hover:bg-primary-500/20 hover:text-white",
      )}
      title={copied ? "Copied" : "Copy number"}
      aria-label={copied ? "Phone number copied" : "Copy phone number"}
    >
      {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
    </button>
  );
}

function QualityDiagnosticsModal({
  diagnostics,
  recent,
  onClose,
}: {
  diagnostics: CallQualityDiagnostics | null;
  recent: CallQualityWindow | null;
  onClose: () => void;
}) {
  const summary = summarizeCallQuality(diagnostics, recent ?? undefined);
  const titleId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const closeButtonRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    const previousFocus = document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;
    closeButtonRef.current?.focus();
    return () => previousFocus?.focus();
  }, []);

  const handleDialogKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
      return;
    }
    if (event.key !== "Tab") return;

    const focusable = Array.from(
      dialogRef.current?.querySelectorAll<HTMLElement>(
        "button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex='-1'])",
      ) ?? [],
    );
    if (focusable.length === 0) {
      event.preventDefault();
      return;
    }

    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  };

  return (
    <div className="absolute inset-0 z-20 flex items-center justify-center bg-surface-950/80 backdrop-blur-md animate-fade-in px-5">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onKeyDown={handleDialogKeyDown}
        className="flex max-h-full w-full max-w-[320px] flex-col rounded-2xl bg-surface-900/90 border border-white/10 shadow-2xl overflow-hidden"
      >
        <div className="flex items-center justify-between border-b border-white/10 bg-white/[0.02] px-4 py-3">
          <div className="flex min-w-0 items-center gap-2">
            <span className={clsx("inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-xl border", summary.className)}>
              <Activity size={15} />
            </span>
            <div className="min-w-0">
              <h3 id={titleId} className="truncate text-sm font-semibold text-white">Call Quality</h3>
              <p className="truncate text-[10px] text-surface-400">{summary.label}</p>
            </div>
          </div>
          <button
            ref={closeButtonRef}
            onClick={onClose}
            className="p-1.5 rounded-lg bg-white/5 hover:bg-white/10 text-surface-300 hover:text-white transition-colors"
            aria-label="Close quality diagnostics"
          >
            <X size={14} />
          </button>
        </div>

        <div className="min-h-0 overflow-y-auto px-4 py-3">
          {diagnostics ? (
            <div className="space-y-1.5">
              {recent && (
                <p className="pb-1 text-[9px] leading-relaxed text-surface-500">
                  Status uses the last {recent.elapsedSeconds}s; counters below are call totals.
                </p>
              )}
              <QualityRow label="Codec" value={diagnostics.codec} />
              <QualityRow label="Microphone" value={audioDeviceStatus(diagnostics.activeInputDevice, diagnostics.rtpInputDeviceAvailable)} />
              <QualityRow label="Speaker" value={audioDeviceStatus(diagnostics.activeOutputDevice, diagnostics.rtpOutputDeviceAvailable)} />
              {audioQualityIssueLabels(diagnostics.rtpQualityIssues).map(issue => (
                <p key={issue} className="text-[10px] text-warning-300">{issue}</p>
              ))}
              <QualityRow
                label="RTP direction"
                value={`${diagnostics.rtpTxExpected ? "TX" : "TX paused"} / ${diagnostics.rtpRxExpected ? "RX" : "RX paused"}`}
              />
              <QualityRow label="Uplink RMS" value={formatDbfs(diagnostics.rtpUplinkRmsDbfs)} />
              <QualityRow label="Uplink peak" value={formatDbfs(diagnostics.rtpUplinkPeakDbfs)} />
              <QualityRow
                label="Limiter"
                value={formatLimiterActivity(
                  diagnostics.rtpInputLimiterHits,
                  diagnostics.rtpInputProcessedSamples,
                )}
              />
              <QualityRow label="RTP TX" value={diagnostics.rtpTxPackets.toString()} />
              <QualityRow label="RTP RX" value={diagnostics.recvPackets.toString()} />
              <QualityRow
                label="RX wrong codec PT"
                value={diagnostics.rtpRxWrongPayloads.toString()}
              />
              <QualityRow
                label="RX invalid frame size"
                value={diagnostics.rtpRxInvalidPayloadSizes.toString()}
              />
              <QualityRow label="TX would-block" value={diagnostics.rtpTxWouldBlock.toString()} />
              <QualityRow label="TX errors" value={diagnostics.rtpTxErrors.toString()} />
              <QualityRow
                label="Mic starvation"
                value={`${diagnostics.rtpInputStarvationFrames} / ${diagnostics.rtpInputStarvationSamples} samples`}
              />
              <QualityRow
                label="Mic drift −/+"
                value={`${diagnostics.rtpInputDriftCompressedFrames} / ${diagnostics.rtpInputDriftExpandedFrames}`}
              />
              <QualityRow
                label="Mic queue"
                value={`${diagnostics.rtpInputQueueDepthSamples} samples`}
              />
              <QualityRow
                label="Jitter depth / target"
                value={`${diagnostics.jbCurrentDepth} / ${diagnostics.jbTargetDepth} frames`}
              />
              <QualityRow
                label="Network jitter current / peak"
                value={formatRtpJitterMs(
                  diagnostics.jbInterarrivalJitterTicks,
                  diagnostics.jbInterarrivalJitterPeakTicks,
                )}
              />
              <QualityRow
                label="Network gaps"
                value={diagnostics.jbNetworkGapFrames.toString()}
              />
              <QualityRow label="Late packets" value={diagnostics.jbPacketsLate.toString()} />
              <QualityRow label="Duplicate packets" value={diagnostics.jbPacketsDuplicate.toString()} />
              <QualityRow label="PLC frames" value={diagnostics.jbPlcGenerated.toString()} />
              <QualityRow label="Empty playout" value={diagnostics.jbEmptyFrames.toString()} />
              <QualityRow
                label="Rebuffer events / frames"
                value={`${diagnostics.jbRebufferEvents} / ${diagnostics.jbRebufferFrames}`}
              />
              <QualityRow label="Capacity drops" value={diagnostics.jbCapacityDiscards.toString()} />
              <QualityRow label="Latency trims" value={diagnostics.jbIntentionalDiscards.toString()} />
              <QualityRow label="Output underruns" value={diagnostics.rtpOutputUnderruns.toString()} />
              <QualityRow label="Input overruns" value={diagnostics.rtpInputOverruns.toString()} />
              <QualityRow label="Input latency drops" value={diagnostics.rtpInputLatencyDrops.toString()} />
              <QualityRow label="Late send ticks" value={diagnostics.rtpSendLateFrames.toString()} />
              <QualityRow label="Stream resets" value={diagnostics.jbStreamResets.toString()} />
              <QualityRow label="SSRC switches" value={diagnostics.jbSsrcSwitches.toString()} />
              <QualityRow label="RTP source updates" value={diagnostics.rtpRemoteSourceChanges.toString()} />
            </div>
          ) : (
            <p className="py-5 text-center text-xs text-surface-400">
              Waiting for RTP diagnostics
            </p>
          )}
        </div>
      </div>
    </div>
  );
}

function QualityRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-center justify-between gap-3 rounded-lg border border-white/10 bg-white/[0.03] px-2.5 py-1.5">
      <span className="text-[10px] text-surface-400">{label}</span>
      <span className="text-[10px] font-medium tabular-nums text-surface-100">{value}</span>
    </div>
  );
}

function CallActionButton({
  icon,
  label,
  active = false,
  activeColor = "primary",
  disabled = false,
  unavailableReason,
  statusReason,
  ariaBusy = false,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  active?: boolean;
  activeColor?: "primary" | "accent" | "danger" | "warning";
  disabled?: boolean;
  unavailableReason?: string;
  statusReason?: string;
  ariaBusy?: boolean;
  onClick?: () => void;
}) {
  const colorMap = {
    primary: "text-white bg-white/10 hover:bg-white/20 border border-white/5",
    accent: "text-accent-300 bg-accent-500/20 shadow-[inset_0_0_12px_rgba(232,184,48,0.2)] border border-accent-400/30",
    danger: "text-white bg-danger-600/40 shadow-[0_0_16px_rgba(220,38,38,0.4)] border border-danger-500/50",
    warning: "text-warning-100 bg-warning-600/40 shadow-[0_0_16px_rgba(202,138,4,0.4)] border border-warning-500/50",
  };

  return (
    <div
      className="active-call-action flex flex-col items-center gap-1.5"
      title={unavailableReason ?? statusReason}
    >
      <button
        onClick={onClick}
        disabled={disabled}
        aria-label={unavailableReason ? `${label}: ${unavailableReason}` : statusReason ? `${label}: ${statusReason}` : label}
        aria-busy={ariaBusy}
        aria-pressed={active}
        className={clsx(
          "active-call-action-button w-11 h-11 sm:w-12 sm:h-12 flex items-center justify-center rounded-xl transition-all duration-300 backdrop-blur-md focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80",
          active
            ? colorMap[activeColor]
            : "text-surface-300 bg-white/5 border border-white/5 hover:bg-white/10 hover:border-white/10 hover:scale-105",
          disabled && "opacity-20 pointer-events-none",
        )}
      >
        {icon}
      </button>
      <span className={clsx(
        "text-[10px] sm:text-xs font-medium tracking-wide transition-colors",
        active ? "text-white" : "text-surface-400"
      )}>
        {label}
      </span>
    </div>
  );
}
