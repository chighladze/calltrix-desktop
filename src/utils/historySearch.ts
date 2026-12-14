import type { CallRecord } from "../types";

function normalizeSearchText(value: string): string {
  return value
    .normalize("NFKD")
    .replace(/\p{M}/gu, "")
    .toLocaleLowerCase()
    .replace(/\s+/g, " ")
    .trim();
}

function normalizeSearchNumber(value: string): string {
  return value.replace(/\D/g, "");
}

export function filterHistoryRecords(
  records: CallRecord[],
  query: string,
  resolveContactName: (phoneNumber: string) => string | null,
): CallRecord[] {
  const normalizedQuery = normalizeSearchText(query);
  if (!normalizedQuery) return records;

  const queryTokens = normalizedQuery.split(" ");
  return records.filter((record) => {
    const contactName = resolveContactName(record.remoteNumber) ?? "";
    const text = normalizeSearchText(
      `${contactName} ${record.remoteName} ${record.remoteNumber}`,
    );
    const number = normalizeSearchNumber(record.remoteNumber);

    return queryTokens.every((token) => {
      if (text.includes(token)) return true;

      const numericToken = normalizeSearchNumber(token);
      return numericToken.length > 0 && number.includes(numericToken);
    });
  });
}
