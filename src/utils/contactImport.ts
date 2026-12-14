import type { ImportContactsResult } from "../types";

export function contactImportSummary(result: ImportContactsResult) {
  const preview = result.errors.slice(0, 5).map(error => `Row ${error.row}: ${error.message.slice(0, 160)}`).join("\n");
  const remaining = result.errors.length > 5 ? `\n${result.errors.length - 5} more row errors.` : "";
  return {
    title: result.errors.length ? "Import completed with errors" : "Import complete",
    message: `Imported ${result.imported} contact${result.imported === 1 ? "" : "s"}.${preview ? `\n${preview}${remaining}` : ""}`,
  };
}
