import type { MyDayCalls, MyDaySummary, TimeFormat } from "../types";
import { formatHistoryTime, getHistoryDayKey } from "./historyPresentation";

export function elapsed(seconds: number, showHours = false): string {
  const whole = Math.max(0, Math.floor(seconds));
  const hours = Math.floor(whole / 3600);
  const parts = [Math.floor(whole / 60) % 60, whole % 60];
  if (hours || showHours) parts.unshift(hours);
  return parts.map(part => String(part).padStart(2, "0")).join(":");
}

export function shortDate(ms: number): string {
  return new Date(ms).toLocaleDateString("en-GB", { day: "numeric", month: "short" });
}

export function dateRange(startMs: number, endMs: number): string {
  // The native range ends at the next local midnight, even on 23- or 25-hour days.
  const last = endMs - 1;
  return getHistoryDayKey(new Date(startMs)) === getHistoryDayKey(new Date(last))
    ? shortDate(startMs)
    : `${shortDate(startMs)} – ${shortDate(last)}`;
}

export function sessionTime(ms: number, timeFormat: TimeFormat): string {
  const date = new Date(ms);
  const clock = formatHistoryTime(date, timeFormat);
  const seconds = String(date.getSeconds()).padStart(2, "0");
  return clock.replace(/:\d\d/, minutes => `${minutes}:${seconds}`);
}

export function onlineActivity(
  day: Pick<MyDaySummary, "startMs" | "endMs" | "asOfMs" | "sessions">,
  now: number,
) {
  const { startMs, endMs, asOfMs, sessions } = day;
  const until = Math.min(Math.max(now, asOfMs), endMs);
  const position = (ms: number) => ((ms - startMs) / (endMs - startMs)) * 100;
  let totalMs = 0;
  let previousEnd = startMs;
  // SQLite orders by start. Keep individual sessions but only count overlaps once.
  const slots = sessions.map(session => {
    const start = Math.max(session.startMs, startMs);
    const end = Math.min(session.endMs ?? until, until);
    totalMs += Math.max(0, end - Math.max(start, previousEnd));
    previousEnd = Math.max(previousEnd, end);
    return {
      start, end, live: session.endMs === null && until < endMs,
      left: position(start), width: Math.max(0, position(end) - position(start)),
    };
  });
  return { totalMs, slots, marker: position(until), live: slots.some(slot => slot.live) };
}

function rate(count: number, total: number): string {
  return total ? `${Math.round(count * 100 / total)}%` : "—";
}

export function callMetrics(calls: MyDayCalls) {
  const incoming = calls.answered + calls.missed + calls.declined;
  const handled = calls.answered + calls.connected;
  return {
    incoming,
    unknown: calls.answered - calls.manualAnswers - calls.autoAnswers,
    answerRate: rate(calls.answered, incoming),
    successRate: rate(calls.connected, calls.outgoing),
    average: handled ? elapsed(Math.round(calls.talkSecs / handled)) : "—",
    longest: handled ? elapsed(calls.longestSecs) : "—",
    withinTen: rate(calls.withinTenSecs, calls.timedAnswers),
    median: calls.medianAnswerMs === null ? "—" : `${(calls.medianAnswerMs / 1000).toFixed(1)}s`,
  };
}
