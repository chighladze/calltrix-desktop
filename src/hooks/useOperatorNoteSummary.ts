import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import type { OperatorNoteSummary, OperatorReminderDueEvent } from "../types";
import { notesApi } from "../utils/api";
import { isOperatorReminderDueEvent } from "../utils/operatorNotes";

const EMPTY_SUMMARY: OperatorNoteSummary = {
  openCount: 0,
  dueCount: 0,
  completedCount: 0,
};

export const OPERATOR_NOTES_CHANGED_EVENT = "operator-notes-changed";
export const OPERATOR_REMINDERS_DUE_EVENT = "operator-reminders-due";
export const OPERATOR_NOTE_COMPOSE_REQUESTED_EVENT = "operator-note-compose-requested";

export function useOperatorNoteSummary() {
  const [summary, setSummary] = useState<OperatorNoteSummary>(EMPTY_SUMMARY);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const inFlightRef = useRef<Promise<void> | null>(null);
  const queuedRef = useRef(false);

  const refresh = useCallback((): Promise<void> => {
    if (inFlightRef.current) {
      queuedRef.current = true;
      return inFlightRef.current;
    }

    const request = notesApi
      .getSummary()
      .then((nextSummary) => {
        if (!mountedRef.current) return;
        setSummary(nextSummary);
        setError(null);
      })
      .catch(() => {
        if (!mountedRef.current) return;
        setError("Notes are temporarily unavailable.");
      })
      .finally(() => {
        if (mountedRef.current) setLoading(false);
        inFlightRef.current = null;
        if (queuedRef.current) {
          queuedRef.current = false;
          void refresh();
        }
      });

    inFlightRef.current = request;
    return request;
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    void refresh();

    let disposed = false;
    const unlisteners: Array<() => void> = [];
    const subscribe = async () => {
      const registered: Array<() => void> = [];
      try {
        registered.push(
          await listen<OperatorNoteSummary>(OPERATOR_NOTES_CHANGED_EVENT, () => {
            void refresh();
          })
        );
        registered.push(
          await listen<OperatorReminderDueEvent>(OPERATOR_REMINDERS_DUE_EVENT, (event) => {
            if (isOperatorReminderDueEvent(event.payload)) {
              void refresh();
            }
          })
        );

        if (disposed) {
          registered.forEach((unlisten) => unlisten());
          return;
        }

        unlisteners.push(...registered);
        await refresh();
      } catch (error) {
        registered.forEach((unlisten) => unlisten());
        throw error;
      }
    };

    void subscribe().catch(() => {
      if (!disposed) setError("Notes updates are temporarily unavailable.");
    });

    return () => {
      disposed = true;
      mountedRef.current = false;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [refresh]);

  return { summary, loading, error, refresh };
}
