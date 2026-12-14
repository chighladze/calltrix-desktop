import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { TransferDialog } from "./TransferDialog";

describe("TransferDialog", () => {
  it("offers only the supported blind-transfer flow", () => {
    const markup = renderToStaticMarkup(
      createElement(TransferDialog, {
        callId: 1001,
        onClose: () => undefined,
      }),
    );

    expect(markup).toContain('role="dialog"');
    expect(markup).toContain('aria-modal="true"');
    expect(markup).toContain(">Blind Transfer</h3>");
    expect(markup).toContain('aria-label="Close transfer"');
    expect(markup).toMatch(/<label for="[^"]+"/);
    expect(markup).toContain('placeholder="Enter number"');
    expect(markup).not.toContain(">Attended</button>");
    expect(markup).not.toContain(">Blind</button>");
  });
});
