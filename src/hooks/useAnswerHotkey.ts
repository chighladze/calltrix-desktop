import { useEffect, useRef, useState } from "react";
import { useAppStore } from "../store/appStore";
import { useCallStore } from "../store/callStore";
import { settingsApi } from "../utils/api";
import {
  DEFAULT_ANSWER_HOTKEY,
  findRingingIncomingCall,
  matchesAnswerHotkey,
  normalizeAnswerHotkey,
} from "../utils/answerHotkey";
import { answerIncomingCall } from "../utils/incomingCallAnswer";
import { subscribeToIncomingCallActionUpdates } from "../utils/incomingCallActionChannel";

const HOTKEY_CAPTURE_SELECTOR = '[data-answer-hotkey-capture="true"]';

export interface UseAnswerHotkeyOptions {
  callId?: number | null;
  enabled?: boolean;
  onAnswerRequested?: (callId: number) => void | Promise<void>;
  onAnswered?: (callId: number) => void;
  onError?: (error: unknown) => void;
}

function isHotkeyCaptureTarget(target: EventTarget | null): boolean {
  return (
    typeof Element !== "undefined" &&
    target instanceof Element &&
    target.closest(HOTKEY_CAPTURE_SELECTOR) !== null
  );
}

export function useAnswerHotkey({
  callId,
  enabled = true,
  onAnswerRequested,
  onAnswered,
  onError,
}: UseAnswerHotkeyOptions = {}): void {
  const settings = useAppStore((state) => state.settings);
  const [loadedHotkey, setLoadedHotkey] = useState<string | null>(null);
  const inFlight = useRef(false);
  const pendingCallIdsRef = useRef(new Set<number>());
  const onAnswerRequestedRef = useRef(onAnswerRequested);
  const onAnsweredRef = useRef(onAnswered);
  const onErrorRef = useRef(onError);

  useEffect(() => {
    onAnswerRequestedRef.current = onAnswerRequested;
    onAnsweredRef.current = onAnswered;
    onErrorRef.current = onError;
  }, [onAnswerRequested, onAnswered, onError]);

  useEffect(
    () =>
      subscribeToIncomingCallActionUpdates((update) => {
        if (update.phase === "pending" || update.phase === "unconfirmed") {
          pendingCallIdsRef.current.add(update.callId);
        } else {
          pendingCallIdsRef.current.delete(update.callId);
        }
      }),
    [],
  );

  useEffect(() => {
    if (settings || loadedHotkey) return undefined;

    let cancelled = false;
    settingsApi
      .getAnswerHotkey()
      .then((hotkey) => {
        if (!cancelled) setLoadedHotkey(hotkey);
      })
      .catch((error: unknown) => {
        if (cancelled) return;

        if (onErrorRef.current) {
          onErrorRef.current(error);
        } else {
          console.error("Failed to load answer hotkey settings:", error);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [loadedHotkey, settings]);

  const configuredHotkey = normalizeAnswerHotkey(
    settings?.answerHotkey ?? loadedHotkey ?? DEFAULT_ANSWER_HOTKEY,
  );

  useEffect(() => {
    if (!enabled) return undefined;

    let active = true;

    const handleKeyDown = (event: KeyboardEvent) => {
      if (
        inFlight.current ||
        isHotkeyCaptureTarget(event.target) ||
        !matchesAnswerHotkey(event, configuredHotkey)
      ) {
        return;
      }

      const ringingCall = findRingingIncomingCall(
        useCallStore.getState().activeCalls,
      );
      const answerCallId = callId ?? ringingCall?.callId;
      if (answerCallId == null) return;

      if (pendingCallIdsRef.current.has(answerCallId)) {
        event.preventDefault();
        event.stopPropagation();
        return;
      }

      event.preventDefault();
      event.stopPropagation();
      inFlight.current = true;

      const delegatedAnswer = onAnswerRequestedRef.current;
      const request = delegatedAnswer
        ? Promise.resolve().then(() => delegatedAnswer(answerCallId))
        : answerIncomingCall(answerCallId, "hotkey");

      void request
        .then(result => {
          if (active && result === "answered") {
            onAnsweredRef.current?.(answerCallId);
          }
        })
        .catch((error: unknown) => {
          if (!active || useCallStore.getState().answerUnconfirmedCallIds.includes(answerCallId)) return;

          if (onErrorRef.current) {
            onErrorRef.current(error);
          } else {
            console.error("Failed to answer incoming call using hotkey:", error);
          }
        })
        .finally(() => {
          inFlight.current = false;
        });
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => {
      active = false;
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [callId, configuredHotkey, enabled]);
}
