import { Mic, MicOff, Phone, PhoneOff, Video, Volume2, VolumeX } from "lucide-react";
import { forwardRef, useImperativeHandle, useState } from "react";
import { useCallStore } from "../store";
import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import { callApi } from "../utils/api";
import {
  getPreCallMute,
  getPreCallSpeakerMute,
  setCallSpeakerMute,
  setPendingCallMute,
  setPreCallMute,
  setPreCallSpeakerMute,
} from "../utils/callMutePreference";
import { getDialerReadiness } from "../utils/dialerReadiness";
import { hangupCall, startOutgoingCall } from "../utils/outgoingCall";
import {
  WINDOWS_ALPHA_CAPABILITIES,
} from "../utils/productCapabilities";
import { AudioSideToggleButton } from "./AudioSideToggleButton";
import { AudioVolumeRail, type AudioVolumeRailTone } from "./AudioVolumeRail";
interface Props {
  selectedAccountId: string;
  speakerVolume: number;
  microphoneVolume: number;
  microphoneVolumeAriaValueText: string;
  microphoneVolumeTone: AudioVolumeRailTone;
  onSpeakerVolumeChange: (value: number) => void;
  onMicrophoneVolumeChange: (value: number) => void;
}

export interface CallControlsHandle {
  placeAudioCall: () => void;
}

export const CallControls = forwardRef<CallControlsHandle, Props>(function CallControls(
  {
    selectedAccountId,
    speakerVolume,
    microphoneVolume,
    microphoneVolumeAriaValueText,
    microphoneVolumeTone,
    onSpeakerVolumeChange,
    onMicrophoneVolumeChange,
  },
  ref,
) {
  const {
    dialInput,
    activeCalls,
    outgoingAttempt,
    toggleMute,
    hangupPendingCallIds,
    hangupUnconfirmedCallIds,
  } = useCallStore();
  const { accounts, getStatus, switchingAccountIds } = useAccountStore();
  const videoEnabled = useAppStore(
    (s) => WINDOWS_ALPHA_CAPABILITIES.videoCalls && s.videoAvailable,
  );
  const calling = outgoingAttempt !== null;
  const [preCallMuted, setPreCallMuted] = useState(() => getPreCallMute());
  const [preCallSpeakerMuted, setPreCallSpeakerMuted] = useState(() => getPreCallSpeakerMute());
  const activeCall = activeCalls.find(
    (call) => call.state !== "disconnected" && !(call.direction === "incoming" && call.state === "ringing"),
  );
  const hasActiveCall = !!activeCall;
  const ringingIncomingCall = activeCalls.find(
    (call) => call.direction === "incoming" && call.state === "ringing",
  );
  const hasIncomingRinging = ringingIncomingCall !== undefined;
  const hangupBusy = activeCall ? hangupPendingCallIds.includes(activeCall.callId) : false;
  const hangupUnconfirmed = activeCall
    ? hangupUnconfirmedCallIds.includes(activeCall.callId)
    : false;
  const selectedAccount = accounts.find((account) => account.id === selectedAccountId);
  const selectedAccountStatus = selectedAccountId ? getStatus(selectedAccountId) : "unregistered";
  const readiness = getDialerReadiness(selectedAccount, selectedAccountStatus, switchingAccountIds.length > 0);
  // Ringing belongs to the separate window or its recovery card. Keep the
  // dialer button in place and prevent a second call while the user decides.
  const canPlaceCall =
    Boolean(dialInput.trim()) &&
    readiness.ready &&
    !calling &&
    !hasActiveCall &&
    !hasIncomingRinging;
  const callButtonTitle = hasIncomingRinging ? "Answer or decline the incoming call first"
    : calling ? "Starting call..." : !readiness.ready ? readiness.message : !dialInput.trim() ? "Enter a number to call" : "Call";

  function handleTogglePreCallMute() {
    const nextMuted = !preCallMuted;
    setPreCallMuted(nextMuted);
    setPreCallMute(nextMuted);
    if (ringingIncomingCall) {
      setPendingCallMute(ringingIncomingCall.callId, nextMuted);
      toggleMute(ringingIncomingCall.callId, nextMuted);
    }
  }

  async function handleTogglePreCallSpeakerMute() {
    const nextMuted = !preCallSpeakerMuted;
    setPreCallSpeakerMuted(nextMuted);
    setPreCallSpeakerMute(nextMuted);
    if (ringingIncomingCall) {
      setCallSpeakerMute(ringingIncomingCall.callId, nextMuted);
    }

    if (!activeCall) {
      return;
    }

    setCallSpeakerMute(activeCall.callId, nextMuted);
    try {
      await callApi.setSpeakerMuted(activeCall.callId, nextMuted);
    } catch (err) {
      setPreCallSpeakerMuted(!nextMuted);
      setPreCallSpeakerMute(!nextMuted);
      setCallSpeakerMute(activeCall.callId, !nextMuted);
      console.error("Speaker mute toggle failed:", err);
    }
  }

  function handleCall(withVideo = false) {
    if (!canPlaceCall) return;
    const result = startOutgoingCall({ number: dialInput, accountId: selectedAccountId, enableVideo: withVideo });
    if (!result.ok) {
      useCallStore.getState().setCallActionError(result.error);
    }
  }

  useImperativeHandle(ref, () => ({
    placeAudioCall: () => {
      if (canPlaceCall) {
        void handleCall(false);
      }
    },
  }));

  async function handleHangup() {
    if (activeCall) await hangupCall(activeCall.callId);
  }

  const mainButtonWidthClass = videoEnabled && !hasActiveCall
    ? "min-w-0 flex-1 max-w-[128px]"
    : "min-w-0 flex-1 max-w-[184px]";

  return (
      <div role="group" aria-label="Call controls" className="grid w-full min-w-0 grid-cols-[20px_40px_minmax(0,1fr)_40px_20px] items-center gap-1.5">
        <AudioVolumeRail
          ariaLabel="Speaker volume"
          onChange={onSpeakerVolumeChange}
          size="compact"
          title={`Speaker volume: ${speakerVolume}%`}
          tone="speaker"
          value={speakerVolume}
        />
        <AudioSideToggleButton
          active={preCallSpeakerMuted}
          activeIcon={<VolumeX size={18} strokeWidth={2.3} />}
          ariaLabel={preCallSpeakerMuted ? "Speaker muted for the next call" : "Speaker on for the next call"}
          inactiveIcon={<Volume2 size={18} strokeWidth={2.1} />}
          onClick={handleTogglePreCallSpeakerMute}
          size="compact"
          tone="warning"
        />
        {hasActiveCall ? (
          <button
            type="button"
            onClick={handleHangup}
            disabled={hangupBusy || hangupUnconfirmed}
            aria-busy={hangupBusy}
            aria-label={hangupUnconfirmed ? "Hang up result unconfirmed; waiting for call state" : "Hang up"}
            className={`${mainButtonWidthClass} focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80 h-12 rounded-xl border border-danger-500/70 bg-danger-500/10 text-danger-300 flex items-center justify-center gap-2 backdrop-blur-md shadow-[0_0_0_1px_rgba(220,38,38,0.15),0_0_20px_rgba(220,38,38,0.25)] transition-all duration-300 hover:bg-danger-500/20 hover:text-danger-200 hover:shadow-[0_0_0_1px_rgba(220,38,38,0.25),0_0_24px_rgba(220,38,38,0.35)] active:scale-95 disabled:cursor-wait disabled:opacity-60`}
            title={hangupUnconfirmed ? "Hang up result unconfirmed; waiting for call state" : hangupBusy ? "Ending call..." : "Hang up"}
          >
            <PhoneOff className="w-5 h-5" strokeWidth={2.5} />
            <span className="text-xs font-semibold">{hangupUnconfirmed ? "Unconfirmed" : hangupBusy ? "Ending…" : "End"}</span>
          </button>
        ) : (
          <div className="flex min-w-0 flex-1 items-center justify-center gap-2">
            <button
              type="button"
              onClick={() => handleCall(false)}
              disabled={!canPlaceCall}
              className={`${mainButtonWidthClass} focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80 h-12 rounded-xl border border-success-500/70 bg-success-500/10 text-success-300 flex items-center justify-center backdrop-blur-md shadow-[0_0_0_1px_rgba(34,197,94,0.15),0_0_20px_rgba(34,197,94,0.25)] transition-all duration-300 hover:bg-success-500/20 hover:text-success-200 hover:shadow-[0_0_0_1px_rgba(34,197,94,0.25),0_0_24px_rgba(34,197,94,0.35)] active:scale-95 disabled:border-white/10 disabled:bg-white/5 disabled:text-surface-500 disabled:opacity-60 disabled:shadow-none disabled:hover:bg-white/5 disabled:hover:text-surface-500 disabled:hover:shadow-none`}
              aria-label="Call"
              title={callButtonTitle}
            >
              <Phone className="w-5 h-5 transition-all" strokeWidth={2.5} />
              <span className="ml-2 text-sm font-semibold">Call</span>
            </button>
            {videoEnabled && (
              <button
                type="button"
                onClick={() => handleCall(true)}
                disabled={!canPlaceCall}
                className="w-12 h-12 rounded-xl border border-primary-500/70 bg-primary-500/10 text-primary-300 flex items-center justify-center backdrop-blur-md shadow-[0_0_0_1px_rgba(99,102,241,0.15),0_0_20px_rgba(99,102,241,0.25)] transition-all duration-300 hover:bg-primary-500/20 hover:text-primary-200 hover:shadow-[0_0_0_1px_rgba(99,102,241,0.25),0_0_24px_rgba(99,102,241,0.35)] active:scale-95 disabled:border-white/10 disabled:bg-white/5 disabled:text-surface-500 disabled:opacity-60 disabled:shadow-none disabled:hover:bg-white/5 disabled:hover:text-surface-500 disabled:hover:shadow-none"
                title={callButtonTitle}
              >
                <Video className="w-5 h-5 transition-all" strokeWidth={2.5} />
              </button>
            )}
          </div>
        )}
        <AudioSideToggleButton
          active={preCallMuted}
          activeIcon={<MicOff size={18} strokeWidth={2.3} />}
          ariaLabel={preCallMuted ? "Microphone muted for the next call" : "Microphone on for the next call"}
          inactiveIcon={<Mic size={18} strokeWidth={2.1} />}
          onClick={handleTogglePreCallMute}
          size="compact"
          tone="danger"
        />
        <AudioVolumeRail
          ariaLabel="Microphone volume"
          ariaValueText={microphoneVolumeAriaValueText}
          onChange={onMicrophoneVolumeChange}
          size="compact"
          title={microphoneVolumeAriaValueText}
          tone={microphoneVolumeTone}
          value={microphoneVolume}
        />
      </div>
  );
});
