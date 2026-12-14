import { AlertCircle, Loader2, Mic, MicOff, Phone, PhoneOff, Video, Volume2, VolumeX } from "lucide-react";
import { forwardRef, useEffect, useId, useImperativeHandle, useRef, useState } from "react";
import { useCallStore } from "../store";
import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import { useIncomingCallActionUpdates } from "../hooks/useIncomingCallActionUpdates";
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
import {
  answerIncomingCall,
  getIncomingAnswerError,
  resolvePrimaryCallAction,
  shouldKeepIncomingAnswerError,
} from "../utils/incomingCallAnswer";
import { AudioSideToggleButton } from "./AudioSideToggleButton";
import { AudioVolumeRail, type AudioVolumeRailTone } from "./AudioVolumeRail";
import { DialerDialog } from "./DialerDialog";
import {
  reduceIncomingCallActionUpdate,
  type IncomingCallActionViewState,
} from "../utils/incomingCallActionChannel";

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

interface CallActionErrorBase {
  title: string;
  message: string;
}

type CallActionError =
  | (CallActionErrorBase & { kind: "outgoing" })
  | (CallActionErrorBase & { kind: "answer"; callId: number });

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
    answerPendingCallIds,
    answerUnconfirmedCallIds,
    hangupPendingCallIds,
    hangupUnconfirmedCallIds,
  } = useCallStore();
  const { accounts, getStatus, switchingAccountIds } = useAccountStore();
  const videoEnabled = useAppStore(
    (s) => WINDOWS_ALPHA_CAPABILITIES.videoCalls && s.videoAvailable,
  );
  const calling = outgoingAttempt !== null;
  const [answeringCallId, setAnsweringCallId] = useState<number | null>(null);
  const [sharedActions, setSharedActions] = useState<Record<number, IncomingCallActionViewState>>({});
  const answeringRef = useRef<number | null>(null);
  const [callError, setCallError] = useState<CallActionError | null>(null);
  const callErrorMessageId = useId();
  const primaryButtonRef = useRef<HTMLButtonElement>(null);
  const [preCallMuted, setPreCallMuted] = useState(() => getPreCallMute());
  const [preCallSpeakerMuted, setPreCallSpeakerMuted] = useState(() => getPreCallSpeakerMute());
  const activeCall = activeCalls.find(
    (call) => call.state !== "disconnected" && !(call.direction === "incoming" && call.state === "ringing"),
  );
  const hasActiveCall = !!activeCall;
  const ringingIncomingCall = activeCalls.find(
    (call) => call.direction === "incoming" && call.state === "ringing",
  );
  const ringingIncomingCallId = ringingIncomingCall?.callId;
  const hasIncomingRinging = ringingIncomingCall !== undefined;
  const primaryAction = resolvePrimaryCallAction(activeCalls);
  const incomingSetupId = ringingIncomingCallId ?? (
    activeCall?.direction === "incoming" && activeCall.state === "connecting" ? activeCall.callId : undefined
  );
  const sharedAction = incomingSetupId === undefined ? undefined : sharedActions[incomingSetupId];
  const answerUnconfirmed = incomingSetupId !== undefined && (answerUnconfirmedCallIds.includes(incomingSetupId) ||
    (sharedAction?.action === "answer" && sharedAction.unconfirmed));
  const answerBusy = incomingSetupId !== undefined && !answerUnconfirmed && (
    answeringCallId === incomingSetupId || answerPendingCallIds.includes(incomingSetupId) || !!sharedAction
  );
  const showAnswerAction = primaryAction.kind === "answer" || answerBusy || answerUnconfirmed;
  const hangupBusy = activeCall ? hangupPendingCallIds.includes(activeCall.callId) : false;
  const hangupUnconfirmed = activeCall
    ? hangupUnconfirmedCallIds.includes(activeCall.callId)
    : false;
  const selectedAccount = accounts.find((account) => account.id === selectedAccountId);
  const selectedAccountStatus = selectedAccountId ? getStatus(selectedAccountId) : "unregistered";
  const readiness = getDialerReadiness(selectedAccount, selectedAccountStatus, switchingAccountIds.length > 0);
  const canPlaceCall =
    Boolean(dialInput.trim()) &&
    readiness.ready &&
    !calling &&
    !hasActiveCall &&
    !hasIncomingRinging;
  const callButtonTitle = hasIncomingRinging ? "Answer or decline the incoming call first"
    : calling ? "Starting call..." : !readiness.ready ? readiness.message : !dialInput.trim() ? "Enter a number to call" : "Call";

  // A popup can close before broadcasting a final action update.
  useEffect(() => {
    setSharedActions(current => {
      const entries = Object.entries(current);
      const live = entries.filter(([, action]) => activeCalls.some(call =>
        call.callId === action.callId && call.direction === "incoming" &&
        (call.state === "ringing" || call.state === "connecting"),
      ));
      return live.length === entries.length ? current : Object.fromEntries(live);
    });
  }, [activeCalls]);

  useIncomingCallActionUpdates((update) => {
    if (update.phase !== "completed" && !useCallStore.getState().activeCalls.some(call =>
      call.callId === update.callId && call.direction === "incoming" && (call.state === "ringing" || call.state === "connecting"),
    )) return;
    setSharedActions(current => {
      const previous = current[update.callId] ?? null;
      const next = reduceIncomingCallActionUpdate(previous, update);
      if (next === previous) return current;
      if (next?.pending || next?.unconfirmed) return { ...current, [update.callId]: next };
      if (!previous) return current;
      const remaining = { ...current };
      delete remaining[update.callId];
      return remaining;
    });
    if (update.action !== "answer") return;
    if (update.phase === "completed") {
      setCallError((current) =>
        current?.kind === "answer" && current.callId === update.callId ? null : current,
      );
    } else if (update.phase === "failed") {
      setCallError({
        kind: "answer",
        callId: update.callId,
        title: "Answer Failed",
        message: update.message ?? "Could not answer the incoming call. Please try again.",
      });
    }
  });

  useEffect(() => {
    setCallError((current) => {
      if (!current) return current;
      if (current.kind === "outgoing") {
        return ringingIncomingCallId === undefined ? current : null;
      }

      return shouldKeepIncomingAnswerError(current.callId, ringingIncomingCallId)
        ? current
        : null;
    });
  }, [ringingIncomingCallId]);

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

  async function handleAnswer() {
    const calls = useCallStore.getState();
    const action = resolvePrimaryCallAction(calls.activeCalls);
    if (action.kind !== "answer" || answeringRef.current === action.callId || sharedActions[action.callId] ||
      calls.answerPendingCallIds.includes(action.callId) || calls.answerUnconfirmedCallIds.includes(action.callId)) return;

    answeringRef.current = action.callId;
    setAnsweringCallId(action.callId);
    setCallError(null);
    try {
      await answerIncomingCall(action.callId);
    } catch (error) {
      if (useCallStore.getState().answerUnconfirmedCallIds.includes(action.callId)) return;
      const currentRingingCallId = useCallStore
        .getState()
        .activeCalls.find(
          (call) => call.direction === "incoming" && call.state === "ringing",
        )?.callId;
      if (shouldKeepIncomingAnswerError(action.callId, currentRingingCallId)) {
        setCallError({
          kind: "answer",
          callId: action.callId,
          title: "Answer Failed",
          message: getIncomingAnswerError(error),
        });
      }
      console.error("Failed to answer incoming call");
    } finally {
      if (answeringRef.current === action.callId) {
        answeringRef.current = null;
        setAnsweringCallId(null);
      }
    }
  }

  async function handleHangup() {
    if (activeCall) await hangupCall(activeCall.callId);
  }

  const mainButtonWidthClass = videoEnabled && !hasActiveCall && !showAnswerAction
    ? "min-w-0 flex-1 max-w-[128px]"
    : "min-w-0 flex-1 max-w-[184px]";

  return (
    <>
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
        {showAnswerAction ? (
          <button
            ref={primaryButtonRef}
            type="button"
            onClick={() => void handleAnswer()}
            disabled={answerBusy || answerUnconfirmed || primaryAction.kind !== "answer"}
            aria-busy={answerBusy}
            className={`${mainButtonWidthClass} focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80 h-12 rounded-xl border border-success-500/80 bg-success-500/20 text-success-200 flex items-center justify-center gap-2 backdrop-blur-md shadow-[0_0_0_1px_rgba(34,197,94,0.2),0_0_24px_rgba(34,197,94,0.35)] transition-all duration-300 hover:bg-success-500/30 hover:text-white hover:shadow-[0_0_0_1px_rgba(34,197,94,0.3),0_0_28px_rgba(34,197,94,0.45)] active:scale-95 disabled:cursor-wait disabled:opacity-75`}
            aria-label={answerUnconfirmed ? "Answer result unconfirmed; waiting for call state" : "Answer incoming call"}
            title={answerUnconfirmed ? "Answer result unconfirmed; waiting for call state" : answerBusy ? "Incoming call action in progress" : "Answer incoming call"}
          >
            {answerBusy ? (
              <Loader2
                className="h-5 w-5 animate-spin motion-reduce:animate-none"
                strokeWidth={2.4}
              />
            ) : (
              <Phone className="h-5 w-5" strokeWidth={2.5} />
            )}
            <span className="text-xs font-semibold tracking-wide">
              {answerUnconfirmed ? "Unconfirmed" : answerBusy ? "Please wait..." : "Answer"}
            </span>
          </button>
        ) : hasActiveCall ? (
          <button
            ref={primaryButtonRef}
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
              ref={primaryButtonRef}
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
      {callError && (
        <DialerDialog title={callError.title} role="alertdialog" descriptionId={callErrorMessageId}
          onClose={() => setCallError(null)} returnFocusRef={primaryButtonRef} maxWidthClass="max-w-[280px]">
          <div className="flex flex-col items-center">
            <div className="mb-3 flex h-11 w-11 items-center justify-center rounded-2xl bg-danger-500/20 text-danger-400">
              <AlertCircle className="h-5 w-5" strokeWidth={2.2} aria-hidden="true" />
            </div>
            <p id={callErrorMessageId} className="mb-4 break-words text-center text-xs leading-relaxed text-surface-300">
              {callError.message}
            </p>
            <button type="button" data-dialog-initial-focus="true" onClick={() => setCallError(null)}
              className="w-full rounded-xl bg-danger-600 py-2 text-xs font-semibold text-white hover:bg-danger-500 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-danger-300">
              OK
            </button>
          </div>
        </DialerDialog>
      )}
    </>
  );
});
