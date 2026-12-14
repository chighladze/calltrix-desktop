import { describe, expect, it } from "vitest";
import type { OperatorNote } from "../types";
import {
  DELETE_OPERATOR_NOTE_CONFIRMATION,
  deriveOperatorNoteSections,
  isOperatorReminderDueEvent,
  resolveOperatorNoteSubjectName,
  upsertOperatorNote,
} from "./operatorNotes";

function note(
  id: string,
  dueAtUtc: string | null,
  completedAtUtc: string | null = null
): OperatorNote {
  return {
    id,
    body: `Follow up ${id}`,
    dueAtUtc,
    createdAt: "2030-06-15T08:00:00.000Z",
    updatedAt: "2030-06-15T08:00:00.000Z",
    completedAt: completedAtUtc,
    notificationAttemptedAt: null,
    contactId: null,
    callRecordId: null,
    accountId: "account-test",
    subjectName: id === "today" ? "Synthetic Contact" : null,
    subjectNumber: null,
  };
}

describe("operator note list sections", () => {
  const now = new Date(2030, 5, 15, 12, 0);

  it("groups open notes by local due status", () => {
    const sections = deriveOperatorNoteSections(
      [
        note("overdue", new Date(2030, 5, 15, 11, 0).toISOString()),
        note("today", new Date(2030, 5, 15, 18, 0).toISOString()),
        note("upcoming", new Date(2030, 5, 16, 9, 0).toISOString()),
        note("plain", null),
      ],
      "open",
      "",
      now
    );

    expect(sections.map((section) => section.kind)).toEqual([
      "overdue",
      "today",
      "upcoming",
      "noReminder",
    ]);
  });

  it("filters completed notes and searches caller context", () => {
    const completed = note("done", null, new Date(2030, 5, 15, 10, 0).toISOString());
    const sections = deriveOperatorNoteSections(
      [note("today", null), completed],
      "all",
      "synthetic",
      now
    );

    expect(sections).toHaveLength(1);
    expect(sections[0].notes.map((item) => item.id)).toEqual(["today"]);
  });

  it("reclassifies a reminder as time advances without changing note data", () => {
    const dueAt = new Date(2030, 5, 15, 12, 1).toISOString();
    const beforeDue = deriveOperatorNoteSections(
      [note("moving", dueAt)],
      "open",
      "",
      new Date(2030, 5, 15, 12, 0)
    );
    const afterDue = deriveOperatorNoteSections(
      [note("moving", dueAt)],
      "open",
      "",
      new Date(2030, 5, 15, 12, 2)
    );

    expect(beforeDue[0].kind).toBe("today");
    expect(afterDue[0].kind).toBe("overdue");
  });

  it("upserts an event-refetched note without creating a duplicate", () => {
    const original = note("saved", null);
    const refreshed = { ...original, body: "Fresh backend value" };
    const inserted = upsertOperatorNote([original], refreshed);

    expect(inserted).toHaveLength(1);
    expect(inserted[0]).toEqual(refreshed);
    expect(upsertOperatorNote([original], note("new", null)).map((item) => item.id)).toEqual([
      "new",
      "saved",
    ]);
  });

  it("does not persist the presentation-only Unknown caller label", () => {
    expect(resolveOperatorNoteSubjectName(null, "")).toBeNull();
    expect(resolveOperatorNoteSubjectName("  ", "  ")).toBeNull();
    expect(resolveOperatorNoteSubjectName(" Directory name ", "SIP name")).toBe("Directory name");
    expect(resolveOperatorNoteSubjectName(null, " SIP name ")).toBe("SIP name");
  });

  it("accepts only positive safe reminder due counts", () => {
    expect(isOperatorReminderDueEvent({ count: 2 })).toBe(true);
    expect(isOperatorReminderDueEvent({ count: 0 })).toBe(false);
    expect(isOperatorReminderDueEvent({ count: -1 })).toBe(false);
    expect(isOperatorReminderDueEvent({ count: 1.5 })).toBe(false);
    expect(isOperatorReminderDueEvent({ count: "2" })).toBe(false);
  });

  it("describes logical deletion without promising secure erasure", () => {
    expect(DELETE_OPERATOR_NOTE_CONFIRMATION).toContain("removed from Notes");
    expect(DELETE_OPERATOR_NOTE_CONFIRMATION).toContain("local database backups");
    expect(DELETE_OPERATOR_NOTE_CONFIRMATION.toLowerCase()).not.toContain(
      "permanently",
    );
  });
});
