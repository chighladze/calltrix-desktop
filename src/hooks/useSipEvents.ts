// Subscribes to SIP events from the Tauri backend.
// Uses event listeners as the primary source of truth and polling as a fallback.

import { type Event, listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { isPermissionGranted, requestPermission } from "@tauri-apps/plugin-notification";
import { useEffect, useState } from "react";
import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import { useCallStore } from "../store/callStore";
import type { ActiveCall, CallState, CallStateEvent, IncomingCallEvent } from "../types";
import { accountApi, callApi, notificationApi, windowApi } from "../utils/api";
import { SECURE_AUDIO_NEGOTIATION_FAILED } from "../utils/callErrorPresentation";
import {
  playConnectBeep,
  playDisconnectBeep,
  startRingback,
  stopRingback,
  startBusyTone,
  stopBusyTone,
  startIncomingRing,
  stopIncomingRing,
  stopAllSounds,
} from "../utils/callSounds";
import {
  clearCallSpeakerMute,
  clearPendingCallMute,
  getCallSpeakerMute,
  getPendingCallMute,
  getPreCallMute,
  getPreCallSpeakerMute,
  setCallSpeakerMute,
  setPendingCallMute,
} from "../utils/callMutePreference";
import { shouldHandleIncomingCallEvent } from "../utils/incomingCallEventGuard";
import { publishIncomingCallActionUpdate, subscribeToIncomingCallActionUpdates, type IncomingCallActionUpdate } from "../utils/incomingCallActionChannel";
import { hasLocalAnswerInFlight, reconcileIncomingAnswerGuards } from "../utils/incomingCallAnswer";
import { reconcileOutgoingCallGuards } from "../utils/outgoingCall";
import { OutgoingRingbackController } from "../utils/outgoingRingback";
import { closeIncomingCallPopupReliably, getOpenIncomingCallPopups, type IncomingPopupWindow } from "../utils/callPopupLifecycle";
import {
  createPositionedPopup, INCOMING_CALL_POPUP_POSITION_KEYS, persistPopupPositionOnMove,
  recheckIncomingPopupPosition, stopTrackingPopupMoves,
} from "../utils/popupWindowPosition";


const CALL_STATES: ReadonlySet<string> = new Set([
  "idle",
  "dialing",
  "ringing",
  "early",
  "connecting",
  "connected",
  "onHold",
  "transferring",
  "disconnected",
]);

function isCallState(value: string): value is CallState {
  return CALL_STATES.has(value);
}

const DEBUG_SIP_EVENTS = false;
const INCOMING_POPUP_WIDTH = 320;
const INCOMING_POPUP_HEIGHT = 430;
const ACTIVE_RECOVERY_POLL_MS = 500;
// Resize and DPI events can arrive in bursts, much faster than a SIP poll.
const POPUP_LAYOUT_GRACE_MS = 1500;
// place_call_popup returns this exact error when its label no longer resolves.
const MISSING_NATIVE_POPUP = "Call window is unavailable";
const IDLE_RECOVERY_POLL_MS = 5000;
const debugLog = (...args: unknown[]) => {
  if (DEBUG_SIP_EVENTS) {
    console.log(...args);
  }
};

// Tracks processed events to prevent duplicates.
const processedEvents = new Set<string>();
const processedEventTimers = new Map<string, ReturnType<typeof setTimeout>>();

// Stores incoming-call popup window references for later cleanup.
const incomingPopups = new Map<number, IncomingPopupWindow>();
const busyToneStopTimers = new Map<number, ReturnType<typeof setTimeout>>();
const callRemovalTimers = new Map<number, ReturnType<typeof setTimeout>>();
const terminalSoundCleanupTimers = new Map<number, ReturnType<typeof setTimeout>>();
const callsEverConnected = new Set<number>();
const terminalSoundPlayed = new Set<number>();
const connectSoundPlayed = new Set<number>();

const closedPopupCalls = new Map<number, number>();
const closingPopupCalls = new Set<number>();
const ringback = new OutgoingRingbackController(
  () => { if (useAppStore.getState().settings?.enableSounds !== false) startRingback(); },
  stopRingback,
);
let incomingRingPlaying = false;
function wasPopupClosed(callId: number): boolean {
  const now = Date.now();
  for (const [id, expires] of closedPopupCalls) if (expires <= now) closedPopupCalls.delete(id);
  return closedPopupCalls.has(callId);
}
function syncCallSounds(calls: ActiveCall[]) {
  const settings = useAppStore.getState().settings;
  const soundsEnabled = settings?.enableSounds !== false;
  const shouldRingIncoming = soundsEnabled && calls.some(call =>
    call.direction === "incoming" && call.state === "ringing",
  );
  // The single loop belongs to incoming ringing until all waiting incoming calls
  // leave that state. Keep outgoing call evidence while its playback is suspended.
  if (shouldRingIncoming || !soundsEnabled) ringback.setPlaybackAllowed(false);
  calls.forEach(call => { if (call.remoteMediaStarted) ringback.markRemoteMediaStarted(call.callId); });
  ringback.syncCalls(soundsEnabled ? calls : []);
  if (shouldRingIncoming && !incomingRingPlaying) startIncomingRing(settings?.volumeRing);
  if (!shouldRingIncoming && incomingRingPlaying) stopIncomingRing();
  incomingRingPlaying = shouldRingIncoming;
  if (soundsEnabled && !shouldRingIncoming) ringback.setPlaybackAllowed(true);
}

async function sendDesktopNotification(title: string, body: string) {
  const settings = useAppStore.getState().settings;
  if (settings?.enableNotifications === false) {
    return;
  }

  try {
    let permissionGranted = await isPermissionGranted();
    if (!permissionGranted) {
      const permission = await requestPermission();
      permissionGranted = permission === "granted";
    }

    if (!permissionGranted) {
      return;
    }

    await notificationApi.notify(title, body);
  } catch {
    console.warn("[SIP] Desktop notification unavailable.");
  }
}

function releaseIncomingPopup(callId: number) {
  const popup = incomingPopups.get(callId);
  if (popup) stopTrackingPopupMoves(popup);
  incomingPopups.delete(callId);
  return popup ?? null;
}

function closePopupWindow(callId: number, popup: IncomingPopupWindow | null) {
  if (closingPopupCalls.has(callId)) return;
  closingPopupCalls.add(callId);
  void closeIncomingCallPopupReliably(callId, popup).finally(() => closingPopupCalls.delete(callId));
}

export function closeIncomingPopup(callId: number) {
  closedPopupCalls.set(callId, Date.now() + 60_000);
  if (closedPopupCalls.size > 256) closedPopupCalls.delete(closedPopupCalls.keys().next().value!);
  closePopupWindow(callId, releaseIncomingPopup(callId));
}

function cleanupSnapshotRemovedCall(callId: number) {
  publishTerminalIncomingActionCompletion(callId);
  closeIncomingPopup(callId);
  ringback.clearCall(callId);
  clearPendingCallMute(callId);
  clearCallSpeakerMute(callId);
  const timers = [
    busyToneStopTimers.get(callId),
    callRemovalTimers.get(callId),
    terminalSoundCleanupTimers.get(callId),
  ];
  timers.forEach((timer) => {
    if (timer) clearTimeout(timer);
  });
  busyToneStopTimers.delete(callId);
  callRemovalTimers.delete(callId);
  terminalSoundCleanupTimers.delete(callId);
  callsEverConnected.delete(callId);
  terminalSoundPlayed.delete(callId);
  connectSoundPlayed.delete(callId);
}

function publishTerminalIncomingActionCompletion(callId: number) {
  publishIncomingCallActionUpdate({
    callId,
    action: "answer",
    phase: "completed",
  });
  publishIncomingCallActionUpdate({
    callId,
    action: "decline",
    phase: "completed",
  });
  publishIncomingCallActionUpdate({
    callId,
    action: "transfer",
    phase: "completed",
  });
}

function reconcileCommandGuards(calls: ActiveCall[]) {
  reconcileIncomingAnswerGuards(calls);
  reconcileOutgoingCallGuards(calls);
}

function prepareIncomingAudio(callId: number) {
  setPendingCallMute(callId, getPreCallMute());
  setCallSpeakerMute(callId, getPreCallSpeakerMute());
}

// Run once on the transition out of incoming setup, whether it was observed
// by event or by snapshot. A late Connected or a resume must not reapply mute.
function finishIncomingSetup(callId: number) {
  callsEverConnected.add(callId);
  publishIncomingCallActionUpdate({ callId, action: "answer", phase: "completed" });
  publishIncomingCallActionUpdate({ callId, action: "decline", phase: "completed" });
  closeIncomingPopup(callId);
  if (getPendingCallMute(callId)) {
    useCallStore.getState().toggleMute(callId, true);
    void callApi.mute(callId, true).catch(() => {
      useCallStore.getState().toggleMute(callId, false);
      console.warn("[SIP] Failed to apply pre-answer mute.");
    }).finally(() => clearPendingCallMute(callId));
  }
  if (getCallSpeakerMute(callId)) {
    void callApi.setSpeakerMuted(callId, true).catch(() => {
      clearCallSpeakerMute(callId);
      console.warn("[SIP] Failed to apply pre-answer speaker mute.");
    });
  }
}

// Handles call state changes from both push events and polling.
function handleCallStateChange(
  callId: number,
  state: string,
  source: string,
  media: Omit<CallStateEvent, "callId" | "state"> = {},
) {
  const { mediaSecurity, mediaError, ...video } = media;
  const secureAudioFailed = state === "disconnected" && mediaError === "secureAudioNegotiationFailed";
  const confirmed = (state === "connected" || state === "onHold") &&
    (mediaSecurity === "tlsSrtp" || mediaSecurity === "tlsRtp" ||
      mediaSecurity === "tcpRtp" || mediaSecurity === "udpRtp")
    ? mediaSecurity : undefined;
  // Capture evidence before presentation dedupe. Only a returned callId binds
  // these observations to a local outgoing attempt.
  if (isCallState(state)) {
    useCallStore.getState().recordOutgoingCallEvent(callId, state, {
      ...video,
      ...(secureAudioFailed && { mediaError }),
      ...(confirmed && { mediaSecurity: confirmed, isEncrypted: confirmed === "tlsSrtp" }),
    });
  }
  // Use a rolling dedupe key, but keep hold/resume transitions more granular.
  const isHoldTransition = state === "onHold" || state === "connected";
  const dedupeKey = state === "disconnected"
    ? `${callId}-disconnected`
    : isHoldTransition
      ? `${callId}-${state}-${source}-${confirmed ?? ""}-${Date.now() >> 8}` // ~256ms granularity for hold states
      : `${callId}-${state}-${Date.now() >> 10}`; // ~1 sec granularity for other states

  if (processedEvents.has(dedupeKey)) {
    debugLog(`[SIP] skipping duplicate ${state} for call ${callId} from ${source}`);
    return;
  }
  processedEvents.add(dedupeKey);
  // Remove dedupe markers after a short retention window.
  const dedupeTimer = setTimeout(() => {
    processedEvents.delete(dedupeKey);
    processedEventTimers.delete(dedupeKey);
  }, 5000);
  processedEventTimers.set(dedupeKey, dedupeTimer);

  debugLog(`[SIP ${source}] call-state change:`, { callId, state });
  const store = useCallStore.getState();
  const soundsEnabled = useAppStore.getState().settings?.enableSounds !== false;

  if (
    (video.localVideoEnabled !== undefined ||
      video.remoteOfferedVideo !== undefined ||
      video.videoNegotiated !== undefined)
  ) {
    store.updateCallVideoState(callId, {
      ...(video.localVideoEnabled !== undefined
        ? { localVideoEnabled: video.localVideoEnabled }
        : {}),
      ...(video.remoteOfferedVideo !== undefined
        ? { remoteOfferedVideo: video.remoteOfferedVideo }
        : {}),
      ...(video.videoNegotiated !== undefined
        ? { videoNegotiated: video.videoNegotiated }
        : {}),
    });
  }

  // Read the previous call state to distinguish resume-from-hold vs first connect.
  const currentCall = store.activeCalls.find(c => c.callId === callId);
  const previousState = currentCall?.state;

  if (state === "disconnected") {
    if (secureAudioFailed && currentCall?.direction === "outgoing" && previousState !== "disconnected") {
      store.setCallActionError(SECURE_AUDIO_NEGOTIATION_FAILED);
    }
    const wasRecording = currentCall?.isRecording === true;
    if (wasRecording) {
      void (async () => {
        try {
          await callApi.stopRecording(callId);
        } catch (err) {
          console.warn("[SIP] Auto stop recording failed:", err);
        } finally {
          useCallStore.getState().toggleRecording(callId, false);
        }
      })();
    }

    publishTerminalIncomingActionCompletion(callId);
    closeIncomingPopup(callId);
    clearPendingCallMute(callId);
    clearCallSpeakerMute(callId);
    stopBusyTone();
    store.updateCallState(callId, "disconnected");
    const hasConversation =
      callsEverConnected.has(callId) ||
      previousState === "connected" ||
      previousState === "onHold" ||
      !!currentCall?.connectedAt;

    const busyLikeDisconnect =
      currentCall?.direction === "outgoing" &&
      !secureAudioFailed &&
      !hasConversation;
    const incomingDeclineLikeDisconnect =
      currentCall?.direction === "incoming" &&
      !hasConversation;
    const shouldPlayDisconnect = hasConversation || incomingDeclineLikeDisconnect;
    const alreadyPlayedTerminalSound = terminalSoundPlayed.has(callId);

    if (soundsEnabled && !alreadyPlayedTerminalSound) {
      if (busyLikeDisconnect && !useCallStore.getState().activeCalls.some(call =>
        call.state === "ringing" || call.state === "early",
      )) {
        terminalSoundPlayed.add(callId);
        startBusyTone();
        const prevTimer = busyToneStopTimers.get(callId);
        if (prevTimer) {
          clearTimeout(prevTimer);
        }
        const timer = setTimeout(() => {
          stopBusyTone();
          busyToneStopTimers.delete(callId);
        }, 2200);
        busyToneStopTimers.set(callId, timer);
      } else if (shouldPlayDisconnect) {
        terminalSoundPlayed.add(callId);
        playDisconnectBeep();
      }
    }

    debugLog("[SIP] set disconnected, will remove in 1.5s");
    const previousRemovalTimer = callRemovalTimers.get(callId);
    if (previousRemovalTimer) clearTimeout(previousRemovalTimer);
    const removalTimer = setTimeout(() => {
      callRemovalTimers.delete(callId);
      callsEverConnected.delete(callId);
      connectSoundPlayed.delete(callId);
      useCallStore.getState().removeActiveCall(callId);
      debugLog("[SIP] removed call", callId, "activeCalls:", useCallStore.getState().activeCalls.length);
      const previousCleanupTimer = terminalSoundCleanupTimers.get(callId);
      if (previousCleanupTimer) clearTimeout(previousCleanupTimer);
      const cleanupTimer = setTimeout(() => {
        terminalSoundPlayed.delete(callId);
        terminalSoundCleanupTimers.delete(callId);
      }, 10000);
      terminalSoundCleanupTimers.set(callId, cleanupTimer);
    }, 1500);
    callRemovalTimers.set(callId, removalTimer);
  } else {
    if (isCallState(state)) {
      store.updateCallState(callId, state, confirmed);
    }
    const updated = useCallStore.getState().activeCalls.find(c => c.callId === callId);
    debugLog(`[SIP] updated state to ${state}, connectedAt: ${updated?.connectedAt}`);

    if (state === "connected") {
      callsEverConnected.add(callId);
      // A state event may precede both the incoming event and the first snapshot.
      if (!currentCall) finishIncomingSetup(callId);
      stopBusyTone();
      // Play connect beep only on the initial connection.
      const isResumeFromHold = previousState === "onHold";
      if (soundsEnabled && !isResumeFromHold && !connectSoundPlayed.has(callId)) {
        connectSoundPlayed.add(callId);
        playConnectBeep();
      }

    } else if (state === "onHold") {
      stopBusyTone();
    }
  }
}

export function useSipEvents() {
  const [inlineCalls, setInlineCalls] = useState<ActiveCall[]>([]);
  useEffect(() => {
    debugLog("[SIP EVENTS] Initializing...");
    let cancelled = false;
    const unlisten: Array<() => void> = [];
    const criticalListenerRegistrations: Array<Promise<void>> = [];
    let recoveryTimer: ReturnType<typeof setTimeout> | null = null;
    let recoveryInFlight = false;
    let nextSnapshotSequence = 0;
    let lastAppliedSnapshotSequence = 0;
    const popupOpening = new Map<number, number>();
    const popupAwaitingReady = new Map<number, number>();
    const popupRetryPending = new Set<number>();
    const popupAttempts = new Map<number, number>();
    const popupMissing = new Map<number, number>();
    const missingSince = new WeakMap<IncomingPopupWindow, number>();
    const unplaceableSince = new WeakMap<IncomingPopupWindow, number>();
    const popupRetryTimers = new Set<ReturnType<typeof setTimeout>>();
    let layoutTimer: ReturnType<typeof setTimeout> | null = null;
    let checkingLayout = false;
    let layoutChanged = false;
    const inlineIds = new Set<number>();
    const deferredLayouts = new Set<number>();
    type PendingActions = Map<IncomingCallActionUpdate["action"], { local: boolean; missingAt?: number }>;
    const popupActions = new Map<number, PendingActions>();
    const syncInlineCalls = (calls: ActiveCall[]) => {
      if (inlineIds.size === 0) return;
      const waiting = calls.filter(call => inlineIds.has(call.callId) &&
        call.direction === "incoming" && (call.state === "ringing" || call.state === "connecting"));
      inlineIds.clear();
      for (const call of waiting) inlineIds.add(call.callId);
      setInlineCalls(waiting);
    };
    const canPresent = (callId: number, keepExisting = false) => !cancelled && !wasPopupClosed(callId) &&
      useCallStore.getState().activeCalls.some(call => call.callId === callId && call.direction === "incoming" &&
        (call.state === "ringing" || (keepExisting && call.state === "connecting")));
    const presentInline = (callId: number, restoreMain = false) => {
      if (inlineIds.has(callId) || !canPresent(callId, true)) return;
      popupAwaitingReady.delete(callId);
      deferredLayouts.delete(callId);
      releaseIncomingPopup(callId);
      inlineIds.add(callId);
      syncInlineCalls(useCallStore.getState().activeCalls);
      // A failure before native placement skips the usual main-window restore.
      if (restoreMain && useAppStore.getState().settings?.bringToFrontOnIncoming !== false) {
        void windowApi.unminimize().catch(() => { /* Keep the inline controls available. */ });
      }
    };
    const openingPopup = (id: number) =>
      popupOpening.has(id) || popupAwaitingReady.has(id) || popupRetryPending.has(id);
    const openIncomingPopup = async (callId: number) => {
      if (inlineIds.has(callId) || !canPresent(callId) || openingPopup(callId) ||
          incomingPopups.has(callId) || popupActions.has(callId)) return;
      const count = popupAttempts.get(callId) ?? 0;
      if (count >= 2) { presentInline(callId, true); return; }
      const generation = count + 1;
      popupAttempts.set(callId, generation);
      if (popupAttempts.size > 256) popupAttempts.delete(popupAttempts.keys().next().value!);
      popupOpening.set(callId, generation);
      popupAwaitingReady.set(callId, generation);
      const settings = useAppStore.getState().settings;
      let failed = false;
      const retry = () => {
        if (cancelled || failed || popupAttempts.get(callId) !== generation) return;
        failed = true;
        if (popupAwaitingReady.get(callId) === generation) popupAwaitingReady.delete(callId);
        if (popupOpening.get(callId) === generation) popupOpening.delete(callId);
        releaseIncomingPopup(callId);
        if (!canPresent(callId)) return;
        if (generation >= 2) { presentInline(callId, true); return; }
        popupRetryPending.add(callId);
        const timer = setTimeout(() => {
          popupRetryTimers.delete(timer);
          popupRetryPending.delete(callId);
          void openIncomingPopup(callId);
        }, 250);
        popupRetryTimers.add(timer);
      };
      try {
        const popup = await createPositionedPopup({
          label: `incoming-call-${callId}`, kind: "incomingCall",
          windowOptions: {
            url: `/#/incoming-call?callId=${callId}`, title: "Incoming Call",
            width: INCOMING_POPUP_WIDTH, height: INCOMING_POPUP_HEIGHT,
            alwaysOnTop: true, decorations: false, transparent: true,
            resizable: false, minimizable: false, skipTaskbar: true, preventOverflow: true,
          },
          positionKeys: INCOMING_CALL_POPUP_POSITION_KEYS,
          randomize: settings?.randomPopupPosition === true,
          bringMainToFront: settings?.bringToFrontOnIncoming !== false,
          description: "incoming call window", shouldPresent: alreadyPlaced => canPresent(callId, alreadyPlaced),
          onInline: () => {
            if (!failed && popupAttempts.get(callId) === generation) presentInline(callId);
          },
          onReady: () => {
            if (cancelled || failed || popupAttempts.get(callId) !== generation) return;
            if (popupAwaitingReady.get(callId) === generation) popupAwaitingReady.delete(callId);
            if (!canPresent(callId, true)) closeIncomingPopup(callId);
          }, onError: retry,
        });
        if (!cancelled && !failed && !inlineIds.has(callId)) {
          if (canPresent(callId, true)) incomingPopups.set(callId, popup);
          else void closeIncomingCallPopupReliably(callId, popup);
        }
      } catch { retry(); }
      finally { if (popupOpening.get(callId) === generation) popupOpening.delete(callId); }
    };
    const reconcilePopupWindows = async (calls: ActiveCall[], sequence: number) => {
      let popups: Map<number, IncomingPopupWindow>;
      let discoveryFailed = false;
      try {
        popups = await getOpenIncomingCallPopups().catch(error => {
          // A transient WebView lookup failure must not decide how a
          // snapshot-only call is presented for its entire lifetime.
          if (cancelled || sequence !== lastAppliedSnapshotSequence) throw error;
          return getOpenIncomingCallPopups();
        });
      } catch {
        if (cancelled || sequence !== lastAppliedSnapshotSequence) return;
        // Even if enumeration is unavailable the native label can still
        // resolve. Only a call without a known owner needs inline recovery.
        popups = new Map();
        discoveryFailed = true;
      }
      if (cancelled || sequence !== lastAppliedSnapshotSequence) return;
      const current = useCallStore.getState().activeCalls;
      for (const [id, popup] of popups) {
        if (canPresent(id, true)) {
          popupMissing.delete(id);
          popupActions.get(id)?.forEach(owner => { owner.missingAt = undefined; });
          if (inlineIds.has(id)) {
            if (canPresent(id) && !popupActions.has(id)) closePopupWindow(id, popup);
          } else if (!openingPopup(id)) {
            const tracked = incomingPopups.get(id);
            if (tracked) missingSince.delete(tracked);
            else {
              // The renderer may have reloaded while this popup stayed open.
              incomingPopups.set(id, popup);
              persistPopupPositionOnMove(popup, INCOMING_CALL_POPUP_POSITION_KEYS, "incoming call window");
            }
            // The OS can hide, minimize or demote an existing window without
            // destroying it. Reuse recovery polls and never request focus here.
            scheduleLayoutCheck();
          }
          continue;
        }
        const missing = (popupMissing.get(id) ?? 0) + 1;
        popupMissing.set(id, missing);
        if (current.some(call => call.callId === id) || wasPopupClosed(id) || missing >= 2) closeIncomingPopup(id);
      }
      for (const { callId, state } of calls) {
        if (cancelled || sequence !== lastAppliedSnapshotSequence) return;
        if (popups.has(callId) || !canPresent(callId, true) || openingPopup(callId)) continue;
        const pending = popupActions.get(callId);
        if (pending) {
          // A lost popup cannot report its result. Verify absence twice, with a
          // fresh Ringing snapshot started after the first native window lookup.
          // Never settle a live command or replay any action from this check.
          for (const [action, owner] of pending) {
            if (cancelled || sequence !== lastAppliedSnapshotSequence) return;
            if (owner.local || (action === "answer" && hasLocalAnswerInFlight(callId))) continue;
            owner.missingAt ??= nextSnapshotSequence;
            if (sequence <= owner.missingAt || state !== "ringing" || !canPresent(callId)) continue;
            const tracked = incomingPopups.get(callId);
            try {
              // Even a no-space reply proves the action owner still exists.
              // After a renderer reload we may have only its call ID.
              if (tracked) await recheckIncomingPopupPosition(tracked);
              else await windowApi.placeCallPopup({
                kind: "incomingCall", label: `incoming-call-${callId}`, savedPosition: null,
                randomize: false, focus: false, bringMainToFront: false,
              });
              owner.missingAt = undefined;
              continue;
            } catch (error) {
              if (error !== MISSING_NATIVE_POPUP) continue;
            }
            if (cancelled || sequence !== lastAppliedSnapshotSequence) return;
            if (!canPresent(callId) || popupActions.get(callId)?.get(action) !== owner ||
                incomingPopups.get(callId) !== tracked || (action === "answer" && hasLocalAnswerInFlight(callId))) continue;
            pending.delete(action);
            if (!pending.size) popupActions.delete(callId);
            publishIncomingCallActionUpdate({
              callId, action, phase: "failed", message: "The incoming window closed. This call is still ringing. You can try again.",
            });
            presentInline(callId, true);
          }
        } else if (state === "ringing" && canPresent(callId) && !inlineIds.has(callId)) {
          const tracked = incomingPopups.get(callId);
          if (tracked) {
            // WebView enumeration can miss a live window. Verify its exact
            // native label before ever spending a creation attempt.
            if (!missingSince.has(tracked)) missingSince.set(tracked, sequence);
            scheduleLayoutCheck();
          } else if (discoveryFailed) {
            presentInline(callId, true);
          } else {
            void openIncomingPopup(callId);
          }
        }
      }
    };
    const layoutDeferred = (id: number) => {
      if (!popupActions.has(id) && canPresent(id)) return false;
      deferredLayouts.add(id);
      return true;
    };
    const recheckPopupLayout = async () => {
      for (const [callId, popup] of [...incomingPopups]) {
        if (incomingPopups.get(callId) !== popup) continue;
        if (!canPresent(callId, true) || openingPopup(callId) || layoutDeferred(callId)) continue;
        deferredLayouts.delete(callId);
        const firstMiss = missingSince.get(popup);
        const checkedAt = lastAppliedSnapshotSequence;
        const stillOwnsWindow = () => incomingPopups.get(callId) === popup &&
          canPresent(callId, true) && !layoutDeferred(callId);
        try {
          const position = await recheckIncomingPopupPosition(popup);
          if (!stillOwnsWindow()) continue;
          // Even a no-space result means native code found the window.
          missingSince.delete(popup);
          if (position !== null) {
            unplaceableSince.delete(popup);
            continue;
          }
          const now = performance.now();
          const first = unplaceableSince.get(popup) ?? now;
          unplaceableSince.set(popup, first);
          if (now - first < POPUP_LAYOUT_GRACE_MS) continue;
          presentInline(callId);
          closePopupWindow(callId, popup);
        } catch (error) {
          // Position/monitor errors do not prove destruction. Rediscovery,
          // a pending action or a terminal event supersedes this lookup.
          if (error !== MISSING_NATIVE_POPUP || firstMiss === undefined || firstMiss >= checkedAt ||
              missingSince.get(popup) !== firstMiss || !stillOwnsWindow()) continue;
          releaseIncomingPopup(callId);
          void openIncomingPopup(callId);
        }
      }
    };
    const scheduleLayoutCheck = () => {
      if (cancelled || !incomingPopups.size) return;
      layoutChanged = true;
      if (checkingLayout || layoutTimer !== null) return;
      layoutTimer = setTimeout(() => {
        layoutTimer = null;
        layoutChanged = false;
        checkingLayout = true;
        void recheckPopupLayout().finally(() => {
          checkingLayout = false;
          if (layoutChanged) scheduleLayoutCheck();
        });
      }, 100);
    };
    // Keep the WebView that owns the IPC promise alive until its result has
    // reached the main window. Placement can race either side of the claim.
    const unsubscribeActions = subscribeToIncomingCallActionUpdates(({ callId, action, phase }, via) => {
      const pending = popupActions.get(callId);
      if (phase === "pending" || phase === "unconfirmed") {
        // A surviving popup can act before the reloaded main window knows
        // about the call. Keep its progress until the first accepted snapshot.
        if (!canPresent(callId, true) && (
          via !== "channel" || lastAppliedSnapshotSequence !== 0 || wasPopupClosed(callId) ||
          useCallStore.getState().activeCalls.some(call => call.callId === callId) ||
          (!pending && popupActions.size >= 256)
        )) return;
        const actions: PendingActions = pending ?? new Map();
        // The synchronous local event precedes its own BroadcastChannel echo.
        if (via === "local" || !actions.has(action)) actions.set(action, { local: via === "local" });
        popupActions.set(callId, actions);
      } else if (pending?.delete(action) && !pending.size) {
        popupActions.delete(callId);
        if (phase === "failed" && deferredLayouts.has(callId)) scheduleLayoutCheck();
      }
    });
    const unsubscribeCalls = useCallStore.subscribe((state, previous) => {
      syncCallSounds(state.activeCalls);
      if (state.activeCalls === previous.activeCalls) return;
      syncInlineCalls(state.activeCalls);
      for (const call of state.activeCalls) {
        if (call.direction !== "incoming") continue;
        const before = previous.activeCalls.find(item => item.callId === call.callId);
        if (!before && (call.state === "ringing" || call.state === "connecting")) {
          prepareIncomingAudio(call.callId);
        } else if ((before?.state === "ringing" || before?.state === "connecting") &&
          (call.state === "connected" || call.state === "onHold" || call.state === "transferring")) {
          finishIncomingSetup(call.callId);
        }
      }
      for (const id of popupActions.keys()) {
        if (lastAppliedSnapshotSequence !== 0 && !canPresent(id, true)) popupActions.delete(id);
      }
      for (const id of deferredLayouts) {
        if (!canPresent(id, true)) deferredLayouts.delete(id);
        else if (canPresent(id) && !popupActions.has(id)) scheduleLayoutCheck();
      }
    });
    const unsubscribeSettings = useAppStore.subscribe(state => {
      syncCallSounds(useCallStore.getState().activeCalls);
      if (state.settings?.enableSounds === false) stopAllSounds();
    });
    syncCallSounds(useCallStore.getState().activeCalls);


    const recoveryDelay = () => {
      const store = useCallStore.getState();
      const hasActiveWork =
        store.activeCalls.some((call) => call.state !== "disconnected") ||
        store.outgoingAttempt !== null ||
        store.answerPendingCallIds.length > 0 ||
        store.hangupPendingCallIds.length > 0 ||
        store.answerUnconfirmedCallIds.length > 0 ||
        store.hangupUnconfirmedCallIds.length > 0 ||
        Object.keys(store.callControlPending).length > 0 ||
        Object.keys(store.callControlUnconfirmed).length > 0;
      return hasActiveWork ? ACTIVE_RECOVERY_POLL_MS : IDLE_RECOVERY_POLL_MS;
    };

    const scheduleRecovery = () => {
      if (cancelled || recoveryTimer !== null) return;
      recoveryTimer = setTimeout(() => {
        recoveryTimer = null;
        void runRecoveryCycle();
      }, recoveryDelay());
    };

    const runRecoveryCycle = async () => {
      if (cancelled || recoveryInFlight) return;
      recoveryInFlight = true;

      try {
        const events = await callApi.pollEvents();
        if (!cancelled && events.length > 0) {
          debugLog("[SIP POLL] Received event count", events.length);
          for (const evt of events) {
            handleCallStateChange(evt.callId, evt.state, "POLL", {
              localVideoEnabled: evt.localVideoEnabled,
              mediaSecurity: evt.mediaSecurity,
              mediaError: evt.mediaError,
              remoteOfferedVideo: evt.remoteOfferedVideo,
              videoNegotiated: evt.videoNegotiated,
            });
          }
        }
      } catch {
        // Push events and the next bounded recovery cycle remain available.
      }

      if (cancelled) {
        recoveryInFlight = false;
        return;
      }

      const request = {
        sequence: ++nextSnapshotSequence,
        startedRevision: useCallStore.getState().callRevision,
      };
      try {
        const snapshots = await callApi.getActiveCalls();
        if (!cancelled) {
          const result = useCallStore
            .getState()
            .syncActiveCalls(snapshots, request, lastAppliedSnapshotSequence);
          if (result.applied) {
            const firstSnapshot = lastAppliedSnapshotSequence === 0;
            lastAppliedSnapshotSequence = result.lastAppliedSequence;
            if (firstSnapshot) {
              for (const [callId, actions] of popupActions) {
                if (canPresent(callId, true)) continue;
                popupActions.delete(callId);
                for (const action of actions.keys()) {
                  publishIncomingCallActionUpdate({ callId, action, phase: "completed" });
                }
              }
            }
            reconcileCommandGuards(snapshots);
            result.removedCallIds.forEach(cleanupSnapshotRemovedCall);
            syncCallSounds(result.activeCalls);
            void reconcilePopupWindows(result.activeCalls, request.sequence);
            if (result.activeCalls.length === 0) stopAllSounds();
          }
        }
      } catch {
        // A snapshot failure does not invalidate already processed events.
      } finally {
        recoveryInFlight = false;
        scheduleRecovery();
      }
    };

    // Startup registration catch-up for race conditions before listeners are attached.
    const pollRegStatus = async () => {
      try {
        // Fetch from backend if the store is not populated yet.
        let accounts = useAccountStore.getState().accounts;
        if (accounts.length === 0) {
          accounts = await accountApi.getAll();
        }
        for (const account of accounts) {
          if (cancelled) return;
          const before = useAccountStore.getState().registrationStatuses[account.id];
          const status = await accountApi.getRegistrationStatus(account.id);
          if (!cancelled) useAccountStore.getState().applyRegistrationSnapshot(account.id, status, before);
        }
      } catch {
        // Ignore and retry on next scheduled pass.
      }
    };
    // Retry on staggered delays shortly after mount.
    const timers = [
      setTimeout(() => { if (!cancelled) pollRegStatus(); }, 500),
      setTimeout(() => { if (!cancelled) pollRegStatus(); }, 2000),
      setTimeout(() => { if (!cancelled) pollRegStatus(); }, 5000),
    ];

    // Primary event channel: Tauri push events.
    const appWindow = getCurrentWebviewWindow();

    const registerEvent = async <T,>(
      eventName: string,
      handler: (event: Event<T>) => void,
    ) => {
      const guardedHandler = (event: Event<T>) => {
        if (!cancelled) handler(event);
      };
      try {
        const unlistenWindow = await appWindow.listen<T>(eventName, guardedHandler);
        if (cancelled) {
          unlistenWindow();
        } else {
          unlisten.push(unlistenWindow);
        }
      } catch (err) {
        if (cancelled) return;
        console.warn(`[SIP] window.listen failed for ${eventName}, fallback to global listen`, err);
        try {
          const unlistenGlobal = await listen<T>(eventName, guardedHandler);
          if (cancelled) {
            unlistenGlobal();
          } else {
            unlisten.push(unlistenGlobal);
          }
        } catch (fallbackErr) {
          console.warn(`[SIP] global listen failed for ${eventName}:`, fallbackErr);
        }
      }
    };

    for (const event of ["tauri://move", "tauri://resize", "tauri://scale-change", "tauri://focus"]) {
      void registerEvent(event, scheduleLayoutCheck);
    }

    // Call state updates
    criticalListenerRegistrations.push(registerEvent<CallStateEvent>("sip-call-state", (event) => {
      debugLog("[SIP EVENT] call-state received");
      handleCallStateChange(event.payload.callId, event.payload.state, "EVENT", {
        localVideoEnabled: event.payload.localVideoEnabled,
        mediaSecurity: event.payload.mediaSecurity,
        mediaError: event.payload.mediaError,
        remoteOfferedVideo: event.payload.remoteOfferedVideo,
        videoNegotiated: event.payload.videoNegotiated,
      });
    }));

    criticalListenerRegistrations.push(registerEvent<{ callId: number }>("sip-remote-media-started", ({ payload }) => {
      if (!Number.isSafeInteger(payload.callId) || payload.callId <= 0) return;
      ringback.markRemoteMediaStarted(payload.callId);
      useCallStore.getState().markRemoteMediaStarted(payload.callId);
    }));

    // Incoming call handling
    criticalListenerRegistrations.push(registerEvent<IncomingCallEvent>(
      "sip-incoming-call", (event) => {
        debugLog("[SIP EVENT] incoming-call received");
        const { callId, remoteNumber, remoteName, remoteUri } = event.payload;
        const remoteOfferedVideo = event.payload.remoteOfferedVideo === true;

        // A delayed duplicate must not restart ringing, notifications, or popup work.
        if (wasPopupClosed(callId) || !shouldHandleIncomingCallEvent(
          callId,
          useCallStore.getState().activeCalls,
          incomingPopups.has(callId),
        )) {
          console.warn("[SIP] Popup already open for call", callId, "— skipping duplicate");
          return;
        }
        const newCall: ActiveCall = {
          id: `${callId}`,
          callId,
          remoteUri,
          remoteName,
          remoteNumber,
          direction: "incoming",
          state: "ringing",
          startedAt: new Date().toISOString(),
          connectedAt: null,
          durationSecs: 0,
          isMuted: getPreCallMute(),
          isOnHold: false,
          isRecording: false,
          isEncrypted: false,
          inConference: false,
          localVideoEnabled: false,
          remoteOfferedVideo,
          videoNegotiated: false,
          accountId: "",
        };
        useCallStore.getState().addActiveCall(newCall);
        callsEverConnected.delete(callId);
        terminalSoundPlayed.delete(callId);
        connectSoundPlayed.delete(callId);

        void sendDesktopNotification("Incoming call", "Open Calltrix to view caller details");

        void openIncomingPopup(callId);
      },
    ));

    // Registration status updates
    void registerEvent<{ accountId: string; status: string; message: string }>(
      "sip-reg-status", (event) => {
        const { accountId, status, message } = event.payload;
        useAccountStore.getState().applyRegistrationEvent(accountId, status, message);
      },
    );

    // Incoming message notification
    void registerEvent<{ remoteNumber: string; remoteName: string; content: string }>(
      "sip-incoming-message",
      () => {
        void sendDesktopNotification(
          "New SIP message",
          "Open Calltrix to read it.",
        );
      },
    );

    void Promise.all(criticalListenerRegistrations).then(() => {
      if (!cancelled) void runRecoveryCycle();
    });

    return () => {
      cancelled = true;
      unsubscribeActions();
      unsubscribeCalls();
      unsubscribeSettings();
      popupRetryTimers.forEach(clearTimeout);
      popupOpening.clear();
      popupAwaitingReady.clear();
      popupRetryPending.clear();
      for (const id of incomingPopups.keys()) releaseIncomingPopup(id);
      ringback.reset();
      incomingRingPlaying = false;
      if (recoveryTimer !== null) clearTimeout(recoveryTimer);
      if (layoutTimer !== null) clearTimeout(layoutTimer);
      timers.forEach(clearTimeout);
      busyToneStopTimers.forEach(clearTimeout);
      busyToneStopTimers.clear();
      callRemovalTimers.forEach(clearTimeout);
      callRemovalTimers.clear();
      terminalSoundCleanupTimers.forEach(clearTimeout);
      terminalSoundCleanupTimers.clear();
      processedEventTimers.forEach(clearTimeout);
      processedEventTimers.clear();
      processedEvents.clear();
      callsEverConnected.clear();
      terminalSoundPlayed.clear();
      connectSoundPlayed.clear();
      stopAllSounds();
      unlisten.forEach((fn) => fn());
    };
  }, []);
  return inlineCalls;
}
