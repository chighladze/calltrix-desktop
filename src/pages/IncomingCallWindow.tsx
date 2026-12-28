import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { ArrowRightLeft, Loader2, Phone, PhoneOff, User, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useAnswerHotkey, type UseAnswerHotkeyOptions } from "../hooks/useAnswerHotkey";
import { useIncomingCallActionUpdates } from "../hooks/useIncomingCallActionUpdates";
import { useCallStore } from "../store/callStore";
import type { ActiveCall, IncomingRedirectPayload } from "../types";
import { callApi } from "../utils/api";
import { notifyCallPopupReady } from "../utils/callPopupLifecycle";
import {
  answerIncomingCall,
  getIncomingAnswerError,
  reconcileIncomingAnswerGuardStatus,
} from "../utils/incomingCallAnswer";
import {
  declineIncomingCall,
  reconcileHangupGuardStatus,
} from "../utils/outgoingCall";
import {
  createIncomingActionGate,
  type PendingIncomingAction,
} from "../utils/incomingCallActions";
import {
  publishIncomingCallActionUpdate,
  reduceIncomingCallActionUpdate,
  type IncomingCallActionUpdate,
  type IncomingCallActionViewState,
} from "../utils/incomingCallActionChannel";

const TRANSFER_KEYPAD_KEYS = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "0", "#"] as const;
const UNCONFIRMED_RECOVERY_POLL_MS = 500;
type DetailsStatus = "loading" | "ready" | "error";
type IncomingCallDetails = Pick<ActiveCall, "callId" | "remoteName" | "remoteNumber" | "remoteOfferedVideo">;

function PopupAnswerHotkey(options: UseAnswerHotkeyOptions) {
  useAnswerHotkey(options);
  return null;
}

export function IncomingCallWindow() {
  useEffect(() => { notifyCallPopupReady("incomingCall"); }, []);
  const [params, setParams] = useState<IncomingCallDetails | null>(null);
  const [detailsStatus, setDetailsStatus] = useState<DetailsStatus>("loading");
  const closeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    let cancelled = false;
    const searchPart = window.location.hash.split("?")[1] || "";
    const urlParams = new URLSearchParams(searchPart);
    const callId = Number(urlParams.get("callId"));
    if (callId && !Number.isNaN(callId)) {
      // Start with a privacy-safe placeholder, then resolve caller details
      // through the typed backend API instead of exposing them in the URL.
      setParams({ callId, remoteName: "", remoteNumber: "", remoteOfferedVideo: false });
      void callApi.getIncomingCallDetails(callId)
        .then((call) => {
          if (cancelled) return;
          setParams({ ...call, callId });
          setDetailsStatus("ready");
        })
        .catch(() => {
          if (cancelled) return;
          setDetailsStatus("error");
          console.error("Failed to load incoming call details");
        });
    }
    return () => {
      cancelled = true;
      if (closeTimerRef.current) {
        clearTimeout(closeTimerRef.current);
      }
    };
  }, []);

  const closeWindowSoon = useCallback(() => {
    if (closeTimerRef.current) return;
    closeTimerRef.current = setTimeout(() => {
      closeTimerRef.current = null;
      void getCurrentWebviewWindow().close();
    }, 100);
  }, []);

  return params && <IncomingCallCard params={params} detailsStatus={detailsStatus} onComplete={closeWindowSoon} />;
}

interface InlineIncomingCallProps {
  call: ActiveCall;
  existingAction?: IncomingCallActionUpdate;
}

export function InlineIncomingCall({ call, existingAction }: InlineIncomingCallProps) {
  const [completedCallId, setCompletedCallId] = useState<number | null>(null);
  const dismiss = useCallback(() => setCompletedCallId(call.callId), [call.callId]);
  if (completedCallId === call.callId || call.direction !== "incoming" ||
    (call.state !== "ringing" && call.state !== "connecting")) return null;

  return <IncomingCallCard key={call.callId} params={call} detailsStatus="ready"
    inlineState={call.state} existingAction={existingAction} onComplete={dismiss} />;
}

function IncomingCallCard({ params, detailsStatus, inlineState, existingAction, onComplete }: {
  params: IncomingCallDetails;
  detailsStatus: DetailsStatus;
  inlineState?: "ringing" | "connecting";
  existingAction?: IncomingCallActionUpdate;
  onComplete: () => void;
}) {
  const [showTransfer, setShowTransfer] = useState(false);
  const [target, setTarget] = useState("");
  const [pendingAction, setPendingAction] = useState<PendingIncomingAction | null>(null);
  const [sharedAction, setSharedAction] = useState<IncomingCallActionViewState | null>(null);
  const [actionError, setActionError] = useState("");
  const sharedActionRef = useRef<IncomingCallActionViewState | null>(null);
  const actionGateRef = useRef(createIncomingActionGate());
  const sharedActionPendingRef = useRef(false);
  const transferToggleRef = useRef<HTMLButtonElement>(null);
  const returnToTransfer = useRef(false);
  useEffect(() => {
    if (!showTransfer && returnToTransfer.current) {
      returnToTransfer.current = false;
      transferToggleRef.current?.focus();
    }
  }, [showTransfer]);
  const mountedRef = useRef(true);
  const completedRef = useRef(false);
  const declineAttemptRef = useRef(0);
  const localCallId = params.callId;
  const storeAnswerPending = useCallStore(state => state.answerPendingCallIds.includes(localCallId));
  const storeDeclinePending = useCallStore(state => state.hangupPendingCallIds.includes(localCallId));
  const answerUnconfirmed = useCallStore(state => state.answerUnconfirmedCallIds.includes(localCallId));
  const declineUnconfirmed = useCallStore(state => state.hangupUnconfirmedCallIds.includes(localCallId));
  const retainedAction = existingAction?.callId === params.callId &&
    (existingAction.phase === "pending" || existingAction.phase === "unconfirmed") ? existingAction : undefined;
  const retainedActionRef = useRef(retainedAction);
  retainedActionRef.current = retainedAction;

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const complete = useCallback(() => {
    if (!mountedRef.current || completedRef.current) return;
    completedRef.current = true;
    onComplete();
  }, [onComplete]);

  const tryStartAction = useCallback((action: PendingIncomingAction) => {
    if (completedRef.current || !mountedRef.current || sharedActionPendingRef.current || retainedActionRef.current) return false;
    if (inlineState) {
      const calls = useCallStore.getState();
      const stillRinging = calls.activeCalls.some(call =>
        call.callId === params.callId && call.direction === "incoming" && call.state === "ringing");
      if (inlineState !== "ringing" || !stillRinging || calls.answerPendingCallIds.includes(params.callId) ||
        calls.answerUnconfirmedCallIds.includes(params.callId) || calls.hangupPendingCallIds.includes(params.callId) ||
        calls.hangupUnconfirmedCallIds.includes(params.callId)) return false;
    }
    return actionGateRef.current.tryStart(action);
  }, [inlineState, params.callId]);

  useIncomingCallActionUpdates((update) => {
    if (completedRef.current || update.callId !== params.callId) return;

    const current = sharedActionRef.current;
    const next = reduceIncomingCallActionUpdate(current, update);
    if (current !== null && next === current && update.phase !== "pending") {
      return;
    }
    sharedActionRef.current = next;
    setSharedAction(next);
    if (update.phase === "pending") {
      sharedActionPendingRef.current = true;
      setPendingAction(update.action);
      setActionError("");
      return;
    }

    if (update.phase === "unconfirmed") {
      sharedActionPendingRef.current = true;
      setPendingAction(null);
      setActionError(
        update.message ?? "Call action result unconfirmed. Waiting for the current call state.",
      );
      return;
    }

    sharedActionPendingRef.current = false;
    actionGateRef.current.finish(update.action);
    setPendingAction(null);
    if (update.phase === "failed") {
      setActionError(
        update.message ?? "The incoming call action failed. Please try again.",
      );
    } else {
      complete();
    }
  });

  const handleAnswerHotkeyError = useCallback((error: unknown) => {
    setActionError(getIncomingAnswerError(error));
    console.error("Answer shortcut failed");
  }, []);

  const handleAnswer = useCallback(async (source?: "hotkey") => {
    if (!tryStartAction("answer")) return;

    setPendingAction("answer");
    setActionError("");
    try {
      if (await answerIncomingCall(params.callId, source) === "answered") complete();
    } catch (error) {
      if (!mountedRef.current || completedRef.current || useCallStore.getState().answerUnconfirmedCallIds.includes(params.callId)) return;
      actionGateRef.current.finish("answer");
      setPendingAction(null);
      setActionError(getIncomingAnswerError(error));
      console.error("Failed to answer incoming call");
    }
  }, [complete, params.callId, tryStartAction]);

  useEffect(() => {
    // The main window reconciles all call actions from its SIP snapshots.
    if (inlineState || (!answerUnconfirmed && !declineUnconfirmed)) {
      return undefined;
    }

    let cancelled = false;
    let recoveryTimer: ReturnType<typeof setTimeout> | null = null;
    let recoveryInFlight = false;

    const scheduleRecovery = () => {
      if (cancelled || recoveryTimer !== null) return;
      recoveryTimer = setTimeout(() => {
        recoveryTimer = null;
        void recoverAuthoritativeState();
      }, UNCONFIRMED_RECOVERY_POLL_MS);
    };

    const recoverAuthoritativeState = async () => {
      if (cancelled || recoveryInFlight) return;
      recoveryInFlight = true;
      let outcomeProven = false;
      const requestRevision = useCallStore.getState().callRevision;
      try {
        const status = await callApi.getIncomingCallStatus(localCallId);
        // A status requested before a late IPC result or a new action cannot
        // prove that the current answer rolled back to Ringing.
        if (cancelled || requestRevision !== useCallStore.getState().callRevision) return;
        if (answerUnconfirmed) {
          outcomeProven = reconcileIncomingAnswerGuardStatus(localCallId, status);
          if (outcomeProven) complete();
        }
        if (declineUnconfirmed) {
          outcomeProven = reconcileHangupGuardStatus(localCallId, status);
          if (outcomeProven) {
            declineAttemptRef.current += 1;
            publishIncomingCallActionUpdate({
              callId: localCallId,
              action: "decline",
              phase: "completed",
            });
            complete();
          }
        }
      } catch {
        // The next bounded pass can still prove the authoritative outcome.
      } finally {
        recoveryInFlight = false;
        if (!cancelled && !outcomeProven) scheduleRecovery();
      }
    };

    void recoverAuthoritativeState();
    return () => {
      cancelled = true;
      if (recoveryTimer !== null) clearTimeout(recoveryTimer);
    };
  }, [answerUnconfirmed, complete, declineUnconfirmed, inlineState, localCallId]);

  const handleDecline = async () => {
    if (!tryStartAction("decline")) return;

    setPendingAction("decline");
    setActionError("");
    const attempt = ++declineAttemptRef.current;
    publishIncomingCallActionUpdate({
      callId: params.callId,
      action: "decline",
      phase: "pending",
    });
    try {
      const result = await declineIncomingCall(params.callId);
      if (!mountedRef.current || completedRef.current || declineAttemptRef.current !== attempt) return;
      if (result.status === "timedOut") {
        publishIncomingCallActionUpdate({
          callId: params.callId,
          action: "decline",
          phase: "unconfirmed",
          message:
            "Decline result unconfirmed. Waiting for the current call state.",
        });
        void result.settlement.then((outcome) => {
          if (!mountedRef.current || completedRef.current || declineAttemptRef.current !== attempt) return;
          if (outcome === "resolved") {
            publishIncomingCallActionUpdate({
              callId: params.callId,
              action: "decline",
              phase: "completed",
            });
            complete();
          } else {
            sharedActionPendingRef.current = false;
            actionGateRef.current.finish("decline");
            const message = "Could not decline the incoming call. Please try again.";
            setActionError(message);
            publishIncomingCallActionUpdate({
              callId: params.callId,
              action: "decline",
              phase: "failed",
              message,
            });
          }
        });
        return;
      }
      if (result.status === "resolved" || result.status === "confirmed") {
        publishIncomingCallActionUpdate({
          callId: params.callId,
          action: "decline",
          phase: "completed",
        });
        complete();
        return;
      }
      throw new Error("Decline command failed");
    } catch {
      if (!mountedRef.current || completedRef.current) return;
      actionGateRef.current.finish("decline");
      setPendingAction(null);
      const message = "Could not decline the incoming call. Please try again.";
      setActionError(message);
      publishIncomingCallActionUpdate({
        callId: params.callId,
        action: "decline",
        phase: "failed",
        message,
      });
      console.error("Failed to decline incoming call");
    }
  };

  async function handleRedirect(targetNumber: string) {
    const normalizedTarget = targetNumber.trim();
    if (!normalizedTarget || !tryStartAction("transfer")) return;

    setPendingAction("transfer");
    setActionError("");
    setTarget(normalizedTarget);
    publishIncomingCallActionUpdate({
      callId: params.callId,
      action: "transfer",
      phase: "pending",
    });
    try {
      const payload: IncomingRedirectPayload = {
        callId: params.callId,
        targetNumber: normalizedTarget,
      };
      await callApi.redirectIncoming(payload);
      if (!mountedRef.current || completedRef.current) return;
      publishIncomingCallActionUpdate({
        callId: params.callId,
        action: "transfer",
        phase: "completed",
      });
      complete();
    } catch {
      if (!mountedRef.current || completedRef.current) return;
      actionGateRef.current.finish("transfer");
      setPendingAction(null);
      const message =
        "Could not transfer the incoming call. Check the target and try again.";
      setActionError(message);
      publishIncomingCallActionUpdate({
        callId: params.callId,
        action: "transfer",
        phase: "failed",
        message,
      });
      console.error("Failed to transfer incoming call");
    }
  }

  const displayName = params.remoteName.trim() || params.remoteNumber.trim() || "Unknown";
  const displayNumber = params.remoteNumber.trim() || "Unknown";
  const inlinePending = retainedAction?.phase === "pending" ? retainedAction.action : null;
  const inlineUnconfirmed = retainedAction?.phase === "unconfirmed" ? retainedAction.action : null;
  const pending = pendingAction ?? (sharedAction?.pending ? sharedAction.action : inlinePending);
  const unconfirmed = sharedAction?.unconfirmed ? sharedAction.action : inlineUnconfirmed;
  const answerPending = pending === "answer" || storeAnswerPending;
  const declining = pending === "decline" || storeDeclinePending;
  const transferring = pending === "transfer";
  const answerResultUnconfirmed = answerUnconfirmed || unconfirmed === "answer";
  const declineResultUnconfirmed = declineUnconfirmed || unconfirmed === "decline";
  const actionBlocked = answerPending || declining || transferring || answerResultUnconfirmed ||
    declineResultUnconfirmed || unconfirmed === "transfer" || inlineState === "connecting";
  const progressMessage = answerResultUnconfirmed
    ? "Answer result unconfirmed. Waiting for the current call state."
    : declineResultUnconfirmed ? "Decline result unconfirmed. Waiting for the current call state."
      : unconfirmed === "transfer" ? "Transfer result unconfirmed. Waiting for the current call state." : actionError;

  if (inlineState) {
    const buttonStyle = "inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300 disabled:opacity-60";
    return (
      <section aria-label={`Incoming call from ${displayName}`} className="min-w-0 border-b border-white/10 bg-surface-900 px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <div aria-live="polite" aria-atomic="true" className="min-w-0 flex-1">
            <p className="text-[10px] font-semibold text-success-300">{inlineState === "connecting" ? "Connecting call" : "Incoming call"}</p>
            <p title={displayName} className="truncate text-xs font-medium text-surface-100">{displayName}</p>
            {params.remoteNumber.trim() && displayNumber !== displayName && (
              <p title={displayNumber} className="truncate text-[10px] text-surface-300">{displayNumber}</p>
            )}
          </div>
          <button type="button" disabled={actionBlocked} aria-busy={answerPending}
            aria-label={answerResultUnconfirmed ? "Answer result unconfirmed; waiting for call state" : "Answer"}
            title="Answer" onClick={() => void handleAnswer()}
            className={`${buttonStyle} border-success-500/50 bg-success-500/15 text-success-200`}>
            {answerPending ? <Loader2 size={16} className="animate-spin motion-reduce:animate-none" /> : <Phone size={16} />}
          </button>
          <button type="button" disabled={actionBlocked} aria-busy={declining}
            aria-label={declineResultUnconfirmed ? "Decline result unconfirmed; waiting for call state" : "Decline"}
            title="Decline" onClick={() => void handleDecline()}
            className={`${buttonStyle} border-danger-500/50 bg-danger-500/15 text-danger-200`}>
            {declining ? <Loader2 size={16} className="animate-spin motion-reduce:animate-none" /> : <PhoneOff size={16} />}
          </button>
          <button ref={transferToggleRef} type="button" disabled={actionBlocked} aria-expanded={showTransfer} aria-busy={transferring}
            title="Transfer call" aria-label="Transfer call"
            onClick={() => { setShowTransfer(!showTransfer); setActionError(""); }}
            className={`${buttonStyle} border-primary-500/50 bg-primary-500/15 text-primary-200`}>
            {transferring ? <Loader2 size={16} className="animate-spin motion-reduce:animate-none" /> : <ArrowRightLeft size={16} />}
          </button>
        </div>
        {params.remoteOfferedVideo && <p className="mt-1 text-[10px] text-warning-300">Video offered. Answer uses audio only.</p>}
        {showTransfer && (
          <form className="mt-2 flex min-w-0 items-center gap-1.5"
            onSubmit={event => { event.preventDefault(); void handleRedirect(target); }}>
            <input type="text" autoFocus aria-label="Transfer target" placeholder="Number or code" value={target}
              onChange={event => setTarget(event.target.value)} disabled={actionBlocked}
              className="h-8 min-w-0 flex-1 rounded-lg border border-white/20 bg-surface-950 px-2 text-xs focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300" />
            <button type="submit" aria-label="Transfer" disabled={actionBlocked || !target.trim()} aria-busy={transferring}
              className="h-8 rounded-lg border border-primary-500/50 px-2 text-xs text-primary-200 focus-visible:ring-2 focus-visible:ring-primary-300 disabled:opacity-60">
              Transfer
            </button>
            <button type="button" aria-label="Cancel transfer" title="Cancel transfer" disabled={actionBlocked}
              className={`${buttonStyle} border-white/20 text-surface-300`}
              onClick={() => { setShowTransfer(false); setActionError(""); transferToggleRef.current?.focus(); }}>
              <X size={16} />
            </button>
          </form>
        )}
        {progressMessage && (
          <p role={answerResultUnconfirmed || declineResultUnconfirmed || unconfirmed === "transfer" ? "status" : "alert"} className="mt-1 text-xs text-danger-300">
            {progressMessage}
          </p>
        )}
      </section>
    );
  }

  return (
    <div
      data-tauri-drag-region
      className="popup-window-shell w-screen h-screen backdrop-blur-3xl flex flex-col items-center [justify-content:safe_center] p-5 text-white overflow-x-hidden overflow-y-auto relative select-none cursor-grab active:cursor-grabbing [&>*]:shrink-0"
    >
      <PopupAnswerHotkey callId={params.callId} enabled={!actionBlocked}
        onAnswerRequested={() => handleAnswer("hotkey")} onError={handleAnswerHotkeyError} />
      <div className="popup-call-glow absolute top-0 inset-x-0 h-40 rounded-full blur-[60px] pointer-events-none" />

      <h3
        data-tauri-drag-region
        className="text-success-400 font-bold text-xs tracking-[0.2em] uppercase mb-5 drop-shadow-sm flex items-center gap-2"
      >
        {showTransfer ? "Transfer Call" : "Incoming Call"}
      </h3>

      {!showTransfer && (
        <div
          data-tauri-drag-region
          className="popup-elevated w-20 h-20 rounded-full flex items-center justify-center mb-4 relative"
        >
          <>
            <div className="absolute inset-0 rounded-full bg-success-500/20 animate-ping opacity-60 pointer-events-none" style={{ animationDuration: "2s" }} />
            <div className="absolute inset-0 rounded-full border border-success-500/30 animate-ping opacity-30 pointer-events-none" style={{ animationDuration: "2s", animationDelay: "0.5s" }} />
          </>
          <User className="w-9 h-9 text-white/80 pointer-events-none" strokeWidth={1.5} />
        </div>
      )}

      <div data-tauri-no-drag className="w-full px-2 mb-1 flex justify-center">
        <h2 title={displayName} className={showTransfer ? "w-full truncate text-[16px] font-medium leading-snug text-center select-text cursor-text" : "w-full line-clamp-2 text-[20px] font-medium leading-snug text-center whitespace-normal break-words select-text cursor-text"}>
          {displayName}
        </h2>
      </div>

      <div data-tauri-no-drag className={showTransfer ? "mb-3 flex items-center justify-center max-w-full px-2" : "mb-8 flex items-center justify-center max-w-full px-2"}>
        <p title={displayNumber} className={showTransfer ? "truncate text-surface-400 font-medium text-xs uppercase tracking-wide select-text cursor-text" : "truncate text-surface-400 font-medium text-sm uppercase tracking-wide select-text cursor-text"}>
          {displayNumber}
        </p>
      </div>

      {detailsStatus !== "ready" && (
        <p
          role="status"
          className="-mt-6 mb-4 px-4 text-center text-[10px] leading-relaxed text-surface-500"
        >
          {detailsStatus === "loading"
            ? "Loading caller details..."
            : "Caller details are unavailable."}
        </p>
      )}

      {!showTransfer && params.remoteOfferedVideo && (
        <p className="-mt-5 mb-4 px-4 text-center text-[10px] leading-relaxed text-warning-300">
          Video was offered, but the Windows alpha answers audio only.
        </p>
      )}

      {showTransfer ? (
        <div className="w-full max-w-[278px] flex flex-col gap-2" data-tauri-no-drag>
          <input
            type="text"
            aria-label="Transfer target"
            value={target}
            onChange={(event) => setTarget(event.target.value)}
            onKeyDown={(event) => {
              if (
                event.key === "Enter" &&
                !event.repeat &&
                !event.nativeEvent.isComposing
              ) {
                event.preventDefault();
                void handleRedirect(target);
              }
            }}
            placeholder="Number or code"
            disabled={actionBlocked}
            autoFocus
            className="h-9 w-full rounded-lg border border-white/10 bg-surface-950/50 px-3 text-center text-sm
                       font-medium tracking-wider text-white outline-none transition-colors placeholder:text-surface-600
                       focus:border-primary-500/60 focus:bg-surface-900/80 disabled:opacity-50"
          />

          <div className="grid grid-cols-3 gap-1.5">
            {TRANSFER_KEYPAD_KEYS.map((digit) => (
              <button
                key={digit}
                type="button"
                onClick={() => setTarget((current) => current + digit)}
                disabled={actionBlocked}
                className="h-8 rounded-lg border border-white/10 bg-white/[0.04] text-base font-semibold
                           leading-none text-white transition-all hover:border-white/20 hover:bg-white/[0.08]
                           active:scale-95 disabled:pointer-events-none disabled:opacity-40"
                aria-label={`Dial ${digit}`}
              >
                {digit}
              </button>
            ))}
          </div>

          {actionError && (
            <p role="alert" className="min-h-[16px] text-center text-[10px] leading-tight text-danger-400">
              {actionError}
            </p>
          )}

          <div className="grid grid-cols-2 gap-2">
            <button
              type="button"
              aria-label="Cancel transfer"
              onClick={() => {
                returnToTransfer.current = true;
                setShowTransfer(false);
                setActionError("");
              }}
              disabled={actionBlocked}
              className="h-9 rounded-lg border border-white/10 bg-white/[0.04] text-surface-300
                         transition-colors hover:bg-white/[0.08] hover:text-white disabled:opacity-50"
            >
              <span className="flex items-center justify-center gap-1.5 text-[11px] font-bold uppercase tracking-wider">
                <X className="h-3.5 w-3.5" />
                Cancel
              </span>
            </button>
            <button
              type="button"
              onClick={() => {
                void handleRedirect(target);
              }}
              disabled={!target.trim() || actionBlocked}
              aria-busy={transferring}
              className="h-9 rounded-lg border border-primary-500/60 bg-primary-600/20 text-primary-200
                         transition-colors hover:bg-primary-500/30 hover:text-white disabled:border-white/10
                         disabled:bg-white/[0.04] disabled:text-surface-500"
            >
              <span className="flex items-center justify-center gap-1.5 text-[11px] font-bold uppercase tracking-wider">
                <ArrowRightLeft className="h-3.5 w-3.5" />
                {transferring ? "..." : "Transfer"}
              </span>
            </button>
          </div>
        </div>
      ) : (
        <div className="flex w-full max-w-[250px] flex-col items-center gap-3" data-tauri-no-drag>
          {(actionError || answerResultUnconfirmed || declineResultUnconfirmed) && (
            <p
              role={answerResultUnconfirmed || declineResultUnconfirmed ? "status" : "alert"}
              className="w-full rounded-lg border border-danger-500/30 bg-danger-500/10 px-2 py-1.5 text-center text-[10px] leading-tight text-danger-300"
            >
              {progressMessage}
            </p>
          )}

          <div className="grid w-full max-w-[220px] grid-cols-2 gap-8">
            <button
              type="button"
              onClick={() => void handleDecline()}
              disabled={actionBlocked}
              aria-busy={pendingAction === "decline"}
              aria-label={declineResultUnconfirmed ? "Decline result unconfirmed; waiting for call state" : "Decline"}
              className="group flex flex-col items-center gap-2 rounded-xl outline-none cursor-pointer disabled:cursor-wait disabled:opacity-60 focus-visible:ring-2 focus-visible:ring-danger-300/80 focus-visible:ring-offset-2 focus-visible:ring-offset-surface-950"
              data-tauri-no-drag
              title={declineResultUnconfirmed ? "Decline result unconfirmed; waiting for call state" : "Decline"}
            >
              <div className="popup-action-orb popup-action-orb-danger">
                {pendingAction === "decline" ? (
                  <Loader2 className="h-6 w-6 animate-spin motion-reduce:animate-none" strokeWidth={2.5} />
                ) : (
                  <PhoneOff className="w-6 h-6" strokeWidth={2.5} />
                )}
              </div>
              <span className="text-[10px] font-bold tracking-wider text-surface-400 group-hover:text-danger-400 uppercase">
                {declineResultUnconfirmed ? "Unconfirmed" : pendingAction === "decline" ? "Declining..." : "Decline"}
              </span>
            </button>

            <button
              type="button"
              onClick={() => void handleAnswer()}
              disabled={actionBlocked}
              aria-busy={answerPending}
              aria-label={answerResultUnconfirmed ? "Answer result unconfirmed; waiting for call state" : "Answer"}
              className="group flex flex-col items-center gap-2 rounded-xl outline-none cursor-pointer disabled:cursor-wait disabled:opacity-60 focus-visible:ring-2 focus-visible:ring-success-300/80 focus-visible:ring-offset-2 focus-visible:ring-offset-surface-950"
              data-tauri-no-drag
              title={answerResultUnconfirmed ? "Answer result unconfirmed; waiting for call state" : "Answer"}
            >
              <div className="popup-action-orb popup-action-orb-success">
                {pendingAction === "answer" ? (
                  <Loader2 className="h-6 w-6 animate-spin motion-reduce:animate-none" strokeWidth={2.4} />
                ) : (
                  <Phone className="w-6 h-6" strokeWidth={2.2} />
                )}
              </div>
              <span className="text-[10px] font-bold tracking-wider text-surface-400 group-hover:text-success-400 uppercase">
                {answerResultUnconfirmed ? "Unconfirmed" : answerPending ? "Answering..." : "Answer"}
              </span>
            </button>
          </div>

          <button
            ref={transferToggleRef}
            type="button"
            onClick={() => {
              setShowTransfer(true);
              setActionError("");
            }}
            disabled={actionBlocked}
            className="absolute bottom-4 right-4 flex h-10 w-10 items-center justify-center rounded-lg border
                       border-primary-500/50 bg-primary-500/10 text-primary-300 shadow-[0_0_0_1px_rgba(14,165,233,0.12),0_0_16px_rgba(14,165,233,0.18)]
                       outline-none transition-colors hover:bg-primary-500/20 hover:text-primary-200 disabled:cursor-wait disabled:opacity-50"
            data-tauri-no-drag
            title="Transfer call"
            aria-label="Transfer call"
          >
            <ArrowRightLeft className="h-4 w-4" strokeWidth={2.2} />
          </button>
        </div>
      )}
    </div>
  );
}
