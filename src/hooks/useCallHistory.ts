import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import type { CallRecord } from "../types";
import { callApi } from "../utils/api";

/** Only the latest request may publish; native commit events trigger refresh. */
export function useCallHistory() {
  const [records, setRecords] = useState<CallRecord[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const generation = useRef(0);
  const mounted = useRef(false);
  const refresh = useCallback(async () => {
    const request = ++generation.current;
    try {
      const result = await callApi.getHistory(100);
      if (mounted.current && request === generation.current) {
        setRecords(result);
        setError(null);
      }
    } catch {
      if (mounted.current && request === generation.current) setError("Call history could not be loaded.");
    } finally {
      if (mounted.current && request === generation.current) setLoading(false);
    }
  }, []);
  const invalidate = useCallback(() => { generation.current += 1; }, []);
  useEffect(() => {
    mounted.current = true;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    // Attach before the initial fetch, so a concurrent commit cannot be missed.
    void listen("call-history-updated", () => { if (!disposed) void refresh(); })
      .then(stop => { if (disposed) stop(); else unlisten = stop; })
      .catch(() => undefined)
      .finally(() => { if (!disposed) void refresh(); });
    return () => { disposed = true; mounted.current = false; invalidate(); unlisten?.(); };
  }, [invalidate, refresh]);
  return { records, setRecords, loading, error, refresh, invalidate };
}
