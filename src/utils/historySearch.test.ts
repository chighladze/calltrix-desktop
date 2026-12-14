import { describe, expect, it } from "vitest";
import type { CallRecord } from "../types";
import { filterHistoryRecords } from "./historySearch";

function record(
  id: string,
  remoteName: string,
  remoteNumber: string,
): CallRecord {
  return {
    id,
    remoteName,
    remoteNumber,
    callType: "outgoing",
    startedAt: "2026-08-12T10:00:00Z",
    durationSecs: 30,
    accountId: "account",
  };
}

const records = [
  record("one", "José Example", "+1 (202) 555-0101"),
  record("two", "Nino Example", "1 212 555 0111"),
  record("three", "", "+1 415 555 0123"),
];

describe("call history search", () => {
  it("matches names without case or diacritic sensitivity", () => {
    const result = filterHistoryRecords(records, "JOSE", () => null);

    expect(result.map((item) => item.id)).toEqual(["one"]);
  });

  it("matches formatted numbers using digits from the query", () => {
    const result = filterHistoryRecords(records, "5550101", () => null);

    expect(result.map((item) => item.id)).toEqual(["one"]);
  });

  it("matches the current contact name resolved from the call number", () => {
    const result = filterHistoryRecords(records, "Tamar", (number) =>
      number.includes("415") ? "Tamar Example" : null,
    );

    expect(result.map((item) => item.id)).toEqual(["three"]);
  });

  it("requires every query token to match the same record", () => {
    const result = filterHistoryRecords(records, "nino 55501", () => null);

    expect(result.map((item) => item.id)).toEqual(["two"]);
  });

  it("returns the original list for a blank query", () => {
    expect(filterHistoryRecords(records, "   ", () => null)).toBe(records);
  });
});
