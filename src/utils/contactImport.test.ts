import { describe, expect, it } from "vitest";
import { contactImportSummary } from "./contactImport";

describe("contact import feedback", () => {
  it("reports imported contacts and partial row failures separately", () => {
    expect(contactImportSummary({ imported: 2, errors: [{ row: 4, message: "Number is required" }] })).toEqual({
      title: "Import completed with errors", message: "Imported 2 contacts.\nRow 4: Number is required",
    });
  });
  it("bounds row previews while retaining the remaining error count", () => {
    const summary = contactImportSummary({ imported: 0, errors: Array.from({ length: 12 }, (_, row) => ({ row, message: "x".repeat(300) })) });
    expect(summary.message).toContain("7 more row errors.");
    expect(summary.message.length).toBeLessThan(1000);
  });
});
