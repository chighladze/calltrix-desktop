export interface LocalDateTimeResult {
  value: string | null;
  error: string | null;
}

function parseIntegerPart(value: string): number | null {
  if (!/^\d+$/.test(value)) return null;
  const parsed = Number(value);
  return Number.isSafeInteger(parsed) ? parsed : null;
}

export function localDateTimeToUtc(
  dateValue: string,
  timeValue: string,
  now = new Date(),
): LocalDateTimeResult {
  const dateParts = dateValue.split("-");
  const timeParts = timeValue.split(":");
  if (dateParts.length !== 3 || timeParts.length < 2) {
    return { value: null, error: "Choose both a reminder date and time." };
  }

  const [year, month, day] = dateParts.map(parseIntegerPart);
  const [hour, minute] = timeParts.slice(0, 2).map(parseIntegerPart);
  if (
    year === null ||
    month === null ||
    day === null ||
    hour === null ||
    minute === null ||
    month < 1 ||
    month > 12 ||
    day < 1 ||
    day > 31 ||
    hour < 0 ||
    hour > 23 ||
    minute < 0 ||
    minute > 59
  ) {
    return { value: null, error: "Enter a valid reminder date and time." };
  }

  const local = new Date(year, month - 1, day, hour, minute, 0, 0);
  if (
    Number.isNaN(local.getTime()) ||
    local.getFullYear() !== year ||
    local.getMonth() !== month - 1 ||
    local.getDate() !== day ||
    local.getHours() !== hour ||
    local.getMinutes() !== minute
  ) {
    return {
      value: null,
      error: "That local time does not exist. Choose another time.",
    };
  }

  if (local.getTime() <= now.getTime()) {
    return { value: null, error: "Choose a reminder time in the future." };
  }

  return { value: local.toISOString(), error: null };
}

export function utcToLocalDateTime(utcValue: string | null): {
  date: string;
  time: string;
} {
  if (!utcValue) return { date: "", time: "" };
  const value = new Date(utcValue);
  if (Number.isNaN(value.getTime())) return { date: "", time: "" };

  const date = [
    value.getFullYear().toString().padStart(4, "0"),
    (value.getMonth() + 1).toString().padStart(2, "0"),
    value.getDate().toString().padStart(2, "0"),
  ].join("-");
  const time = [
    value.getHours().toString().padStart(2, "0"),
    value.getMinutes().toString().padStart(2, "0"),
  ].join(":");

  return { date, time };
}

export function getLocalTimeZoneLabel(): string {
  return Intl.DateTimeFormat().resolvedOptions().timeZone || "local time";
}
