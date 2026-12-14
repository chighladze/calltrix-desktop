import { listen } from "@tauri-apps/api/event";
import { useEffect, useReducer, useState } from "react";
import type { MyDayRange, MyDaySummary } from "../types";
import { myDayApi } from "../utils/api";
import { OPERATOR_NOTES_CHANGED_EVENT, OPERATOR_REMINDERS_DUE_EVENT } from "./useOperatorNoteSummary";

const events = [
  "my-day-changed", "call-history-updated", OPERATOR_NOTES_CHANGED_EVENT, OPERATOR_REMINDERS_DUE_EVENT,
];

export function useMyDay(range: MyDayRange, accountId: string | null) {
  const [day, setDay] = useState<MyDaySummary | null>(null);
  const [now, setNow] = useState(Date.now);
  const [failed, setFailed] = useState(false);
  const [attempt, refresh] = useReducer((n: number) => n + 1, 0);

  useEffect(() => {
    let disposed = false;
    let subscribed = false;
    let reading = false;
    let queued = false;
    let timer: number | undefined;
    let midnight = Infinity;
    let previous = Date.now();
    let offset = new Date(previous).getTimezoneOffset();
    const unlisten: (() => void)[] = [];
    setDay(null);
    setFailed(false);

    // Serialize reads and discard an invalidated result. Paired reminder events
    // and repeated focus changes can queue at most one follow-up read.
    async function reload() {
      if (disposed || !subscribed) return;
      if (reading) {
        queued = true;
        return;
      }
      reading = true;
      do {
        queued = false;
        try {
          const summary = await myDayApi.getSummary(range, accountId);
          if (disposed || queued) continue;
          midnight = summary.refreshAtMs;
          setDay(summary);
          setNow(Date.now());
          setFailed(false);
        } catch {
          if (!disposed && !queued) setFailed(true);
        }
      } while (!disposed && queued);
      reading = false;
    }

    function tick() {
      const current = Date.now();
      const zoneOffset = new Date(current).getTimezoneOffset();
      if (current >= midnight || current < previous || current - previous > 90_000 || offset !== zoneOffset) {
        midnight = Infinity;
        setDay(null);
        void reload();
      }
      previous = current;
      offset = zoneOffset;
      setNow(current);
    }

    function cleanup() {
      disposed = true;
      window.removeEventListener("focus", reload);
      window.clearInterval(timer);
      unlisten.splice(0).forEach(off => off());
    }

    // Subscribe before the first read so a commit during setup cannot be lost.
    // Retry repeats setup, including any failed subscription.
    async function start() {
      for (const event of events) {
        const off = await listen(event, reload);
        if (disposed) {
          off();
          return;
        }
        unlisten.push(off);
      }
      subscribed = true;
      window.addEventListener("focus", reload);
      timer = window.setInterval(tick, 1000);
      await reload();
    }
    void start().catch(() => {
      if (!disposed) {
        cleanup();
        setFailed(true);
      }
    });
    return cleanup;
  }, [range, accountId, attempt]);

  return { day, now, failed, refresh };
}
