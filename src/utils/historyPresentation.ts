import type { CallRecord, TimeFormat } from "../types";

const HISTORY_LOCALE = "en-GB";

function parseHistoryDate(dateValue: string | Date): Date {
  return dateValue instanceof Date ? dateValue : new Date(dateValue);
}

function isValidDate(date: Date): boolean {
  return !Number.isNaN(date.getTime());
}

export function formatHistoryDuration(seconds: number): string {
  const safeSeconds = Math.max(0, Math.floor(seconds));
  if (safeSeconds === 0) return "—";

  const hours = Math.floor(safeSeconds / 3600);
  const minutes = Math.floor((safeSeconds % 3600) / 60);
  const remainingSeconds = safeSeconds % 60;

  if (hours > 0) {
    return `${hours}:${minutes.toString().padStart(2, "0")}:${remainingSeconds
      .toString()
      .padStart(2, "0")}`;
  }

  return `${minutes.toString().padStart(2, "0")}:${remainingSeconds
    .toString()
    .padStart(2, "0")}`;
}

export function formatHistoryTime(
  dateValue: string | Date,
  timeFormat: TimeFormat = "24h",
): string {
  const date = parseHistoryDate(dateValue);
  if (!isValidDate(date)) return "—";

  const minutes = date.getMinutes().toString().padStart(2, "0");
  if (timeFormat === "12h") {
    const hours = date.getHours() % 12 || 12;
    const period = date.getHours() >= 12 ? "PM" : "AM";
    return `${hours}:${minutes} ${period}`;
  }

  return `${date.getHours().toString().padStart(2, "0")}:${minutes}`;
}

export function getHistoryDayKey(dateValue: string | Date): string {
  const date = parseHistoryDate(dateValue);
  if (!isValidDate(date)) return "invalid-date";

  return [
    date.getFullYear(),
    (date.getMonth() + 1).toString().padStart(2, "0"),
    date.getDate().toString().padStart(2, "0"),
  ].join("-");
}

export function millisecondsUntilNextLocalDay(now: Date = new Date()): number {
  const nextDay = new Date(
    now.getFullYear(),
    now.getMonth(),
    now.getDate() + 1,
  );
  return Math.max(1, nextDay.getTime() - now.getTime());
}

export function formatHistoryDayLabel(
  dateValue: string | Date,
  now: Date = new Date(),
): string {
  const date = parseHistoryDate(dateValue);
  if (!isValidDate(date)) return "Unknown date";

  const todayKey = getHistoryDayKey(now);
  if (getHistoryDayKey(date) === todayKey) return "Today";

  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  if (getHistoryDayKey(date) === getHistoryDayKey(yesterday)) return "Yesterday";

  const weekday = date.toLocaleDateString(HISTORY_LOCALE, { weekday: "short" });
  const month = date.toLocaleDateString(HISTORY_LOCALE, { month: "short" });
  const year = date.getFullYear() === now.getFullYear() ? "" : ` ${date.getFullYear()}`;
  return `${weekday}, ${date.getDate()} ${month}${year}`;
}

export function formatHistoryDateTimeLabel(
  dateValue: string | Date,
  timeFormat: TimeFormat = "24h",
): string {
  const date = parseHistoryDate(dateValue);
  if (!isValidDate(date)) return "Unknown date";

  const datePart = date.toLocaleDateString(HISTORY_LOCALE, {
    day: "numeric",
    month: "long",
    year: "numeric",
  });
  return `${datePart} at ${formatHistoryTime(date, timeFormat)}`;
}

export function getHistoryStatusLabel(record: CallRecord): string {
  if (record.callType === "declined") return "Declined";
  if (record.callType === "incoming") return "Incoming";
  if (record.callType === "missed") return "Missed";
  return record.durationSecs > 0 ? "Outgoing" : "Canceled";
}

export interface HistoryRecordGroup {
  key: string;
  label: string | null;
  records: CallRecord[];
}

export function groupHistoryRecords(
  records: CallRecord[],
  showDate: boolean,
  now: Date = new Date(),
): HistoryRecordGroup[] {
  if (!showDate) {
    return records.length > 0 ? [{ key: "all", label: null, records }] : [];
  }

  const groups: HistoryRecordGroup[] = [];
  const groupsByKey = new Map<string, HistoryRecordGroup>();
  for (const record of records) {
    const key = getHistoryDayKey(record.startedAt);
    const existingGroup = groupsByKey.get(key);
    if (existingGroup) {
      existingGroup.records.push(record);
      continue;
    }
    const group = {
      key,
      label: formatHistoryDayLabel(record.startedAt, now),
      records: [record],
    };
    groupsByKey.set(key, group);
    groups.push(group);
  }
  return groups;
}
