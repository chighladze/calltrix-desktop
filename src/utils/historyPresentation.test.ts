import { describe, expect, it } from "vitest";
import type { CallRecord } from "../types";
import {
  formatHistoryDayLabel,
  formatHistoryDuration,
  formatHistoryTime,
  getHistoryDayKey,
  getHistoryStatusLabel,
  groupHistoryRecords,
  millisecondsUntilNextLocalDay,
} from "./historyPresentation";

function callRecord(id: string, startedAt: string): CallRecord {
  return {
    id,
    remoteName: "",
    remoteNumber: id,
    callType: "outgoing",
    startedAt,
    durationSecs: 0,
    accountId: "account",
  };
}

describe("history presentation", () => {
  it("distinguishes an explicit decline from a connected sub-second incoming call", () => {
    const record = callRecord("synthetic", "2026-11-01T00:00:00Z");
    expect(getHistoryStatusLabel({ ...record, callType: "declined" })).toBe("Declined");
    expect(getHistoryStatusLabel({ ...record, callType: "incoming", durationSecs: 0 })).toBe("Incoming");
    expect(getHistoryStatusLabel({ ...record, callType: "missed" })).toBe("Missed");
  });
  it("formats compact, scan-friendly durations", () => {
    expect(formatHistoryDuration(0)).toBe("—");
    expect(formatHistoryDuration(42)).toBe("00:42");
    expect(formatHistoryDuration(138)).toBe("02:18");
    expect(formatHistoryDuration(3904)).toBe("1:05:04");
  });

  it("labels today and yesterday by local calendar day", () => {
    const now = new Date(2026, 6, 27, 0, 15);
    const today = new Date(2026, 6, 27, 23, 45);
    const yesterday = new Date(2026, 6, 26, 23, 55);

    expect(formatHistoryDayLabel(today, now)).toBe("Today");
    expect(formatHistoryDayLabel(yesterday, now)).toBe("Yesterday");
  });

  it("keeps the year only when it adds information", () => {
    const now = new Date(2026, 6, 27, 12, 0);

    expect(formatHistoryDayLabel(new Date(2026, 6, 20, 12, 0), now)).toBe(
      "Mon, 20 Jul",
    );
    expect(formatHistoryDayLabel(new Date(2025, 6, 27, 12, 0), now)).toBe(
      "Sun, 27 Jul 2025",
    );
  });

  it("creates stable local-day keys", () => {
    expect(getHistoryDayKey(new Date(2026, 0, 2, 23, 59))).toBe("2026-01-02");
  });

  it("uses compact 24-hour and 12-hour time copy", () => {
    const afternoon = new Date(2026, 6, 27, 14, 5);

    expect(formatHistoryTime(afternoon, "24h")).toBe("14:05");
    expect(formatHistoryTime(afternoon, "12h")).toBe("2:05 PM");
  });

  it("calculates the next local-day refresh at midnight", () => {
    const justBeforeMidnight = new Date(2026, 6, 27, 23, 59, 59, 500);

    expect(millisecondsUntilNextLocalDay(justBeforeMidnight)).toBe(500);
  });

  it("aggregates interleaved and malformed records into unique day groups", () => {
    const now = new Date(2026, 6, 27, 12, 0);
    const today = new Date(2026, 6, 27, 9, 0).toISOString();
    const records = [
      callRecord("today-1", today),
      callRecord("invalid-1", "not-a-date"),
      callRecord("today-2", today),
      callRecord("invalid-2", "still-not-a-date"),
    ];

    const groups = groupHistoryRecords(records, true, now);

    expect(groups.map((group) => group.key)).toEqual([
      "2026-07-27",
      "invalid-date",
    ]);
    expect(groups.map((group) => group.records.length)).toEqual([2, 2]);
  });

  it("keeps one flat group when date headings are disabled", () => {
    const records = [callRecord("one", new Date(2026, 6, 27, 9, 0).toISOString())];

    expect(groupHistoryRecords(records, false)).toEqual([
      { key: "all", label: null, records },
    ]);
  });
});
