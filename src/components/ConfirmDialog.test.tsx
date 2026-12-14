import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { ConfirmDialog } from "./ConfirmDialog";
import { contactImportSummary } from "../utils/contactImport";

describe("compact confirmation dialog", () => {
  it("keeps multi-row import errors legible and actions outside the scroll region", () => {
    const summary = contactImportSummary({
      imported: 1,
      errors: Array.from({ length: 5 }, (_, index) => ({
        row: index + 2,
        message: `Invalid value ${"x".repeat(150)}`,
      })),
    });
    const markup = renderToStaticMarkup(createElement(ConfirmDialog, {
      isOpen: true,
      title: summary.title,
      message: summary.message,
      confirmLabel: "Close",
      onConfirm: vi.fn(),
      onCancel: vi.fn(),
    }));

    expect(markup).toContain("max-h-[calc(100dvh-2rem)]");
    expect(markup).toContain("overflow-y-auto overscroll-contain");
    expect(markup).toContain("whitespace-pre-wrap");
    expect(markup).toContain("Row 2:");
    expect(markup).toContain("\nRow 3:");
    expect(markup).toContain("Row 6:");
    expect(markup.indexOf("overscroll-contain")).toBeLessThan(markup.indexOf("Close"));
    expect(markup).toContain("w-full shrink-0 gap-2");
  });
});
