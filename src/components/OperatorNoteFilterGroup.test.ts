import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { OperatorNote } from "../types";
import { OperatorNoteFilterGroup } from "./OperatorNoteFilterGroup";

function note(id: string, completed: boolean): OperatorNote {
  return {
    id,
    body: `Note ${id}`,
    dueAtUtc: null,
    createdAt: "2030-06-15T08:00:00.000Z",
    updatedAt: "2030-06-15T08:00:00.000Z",
    completedAt: completed ? "2030-06-15T09:00:00.000Z" : null,
    notificationAttemptedAt: null,
    contactId: null,
    callRecordId: null,
    accountId: null,
    subjectName: null,
    subjectNumber: null,
  };
}

describe("OperatorNoteFilterGroup", () => {
  it("exposes a named button group and the active status without relying on color", () => {
    const markup = renderToStaticMarkup(
      createElement(OperatorNoteFilterGroup, {
        notes: [note("open", false), note("done", true)],
        value: "completed",
        onChange: () => undefined,
      })
    );

    expect(markup).toContain('role="group"');
    expect(markup).toContain('aria-label="Note status filter"');
    expect(markup).toContain('<button type="button" aria-pressed="true"');
    expect(markup).toContain("Open");
    expect(markup).toContain("Completed");
    expect(markup).toContain("All");
  });

  it("caps compact count badges at two digits", () => {
    const notes = Array.from({ length: 105 }, (_, index) => note(String(index), false));
    const markup = renderToStaticMarkup(
      createElement(OperatorNoteFilterGroup, {
        notes,
        value: "open",
        onChange: () => undefined,
      })
    );

    expect(markup).toContain("99+");
  });
});
