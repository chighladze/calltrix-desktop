import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { NotesHelpDialog } from "./NotesHelpDialog";

describe("NotesHelpDialog", () => {
  it("does not render when closed", () => {
    expect(
      renderToStaticMarkup(
        createElement(NotesHelpDialog, {
          isOpen: false,
          onClose: () => undefined,
        }),
      ),
    ).toBe("");
  });

  it("renders an accessible compact usage guide", () => {
    const markup = renderToStaticMarkup(
      createElement(NotesHelpDialog, {
        isOpen: true,
        onClose: () => undefined,
      }),
    );

    expect(markup).toContain('id="notes-help-dialog"');
    expect(markup).toContain('role="dialog"');
    expect(markup).toContain('aria-modal="true"');
    expect(markup).toContain("How Notes &amp; reminders work");
    expect(markup).toContain("Capture a follow-up");
    expect(markup).toContain("Schedule a reminder");
    expect(markup).toContain("Review and complete");
    expect(markup).toContain("Keep the window handy");
    expect(markup).toContain("Stored locally");
    expect(markup).toContain("Got it");
  });
});
