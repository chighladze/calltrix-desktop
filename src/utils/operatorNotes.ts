import type { OperatorNote, OperatorNoteFilter, OperatorReminderDueEvent } from "../types";

export type OperatorNoteSectionKind = "overdue" | "today" | "upcoming" | "noReminder" | "completed";

export interface OperatorNoteSection {
  kind: OperatorNoteSectionKind;
  label: string;
  notes: OperatorNote[];
}

export const DELETE_OPERATOR_NOTE_CONFIRMATION =
  "This note and its reminder will be removed from Notes. Older copies may remain in local database backups.";

const SECTION_LABELS: Record<OperatorNoteSectionKind, string> = {
  overdue: "Overdue",
  today: "Today",
  upcoming: "Upcoming",
  noReminder: "No reminder",
  completed: "Completed",
};

export function upsertOperatorNote(notes: OperatorNote[], saved: OperatorNote): OperatorNote[] {
  const existingIndex = notes.findIndex((note) => note.id === saved.id);
  if (existingIndex < 0) {
    return [saved, ...notes];
  }

  return notes.map((note, index) => (index === existingIndex ? saved : note));
}

export function resolveOperatorNoteSubjectName(
  contactName: string | null | undefined,
  remoteName: string | null | undefined
): string | null {
  return contactName?.trim() || remoteName?.trim() || null;
}

export function isOperatorReminderDueEvent(payload: unknown): payload is OperatorReminderDueEvent {
  if (typeof payload !== "object" || payload === null || !("count" in payload)) {
    return false;
  }

  return (
    typeof payload.count === "number" && Number.isSafeInteger(payload.count) && payload.count > 0
  );
}

function includesQuery(note: OperatorNote, normalizedQuery: string): boolean {
  if (!normalizedQuery) return true;
  return [note.body, note.subjectName, note.subjectNumber].some((value) =>
    value?.toLocaleLowerCase().includes(normalizedQuery)
  );
}

function validTime(value: string | null): number | null {
  if (!value) return null;
  const timestamp = new Date(value).getTime();
  return Number.isNaN(timestamp) ? null : timestamp;
}

export function deriveOperatorNoteSections(
  notes: OperatorNote[],
  filter: OperatorNoteFilter,
  query: string,
  now = new Date()
): OperatorNoteSection[] {
  const normalizedQuery = query.trim().toLocaleLowerCase();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startOfTomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime();

  const buckets: Record<OperatorNoteSectionKind, OperatorNote[]> = {
    overdue: [],
    today: [],
    upcoming: [],
    noReminder: [],
    completed: [],
  };

  for (const note of notes) {
    const completed = note.completedAt !== null;
    if (
      (filter === "open" && completed) ||
      (filter === "completed" && !completed) ||
      !includesQuery(note, normalizedQuery)
    ) {
      continue;
    }

    if (completed) {
      buckets.completed.push(note);
      continue;
    }

    const dueAt = validTime(note.dueAtUtc);
    if (dueAt === null) {
      buckets.noReminder.push(note);
    } else if (dueAt < now.getTime()) {
      buckets.overdue.push(note);
    } else if (dueAt >= startOfToday && dueAt < startOfTomorrow) {
      buckets.today.push(note);
    } else {
      buckets.upcoming.push(note);
    }
  }

  const dueSort = (left: OperatorNote, right: OperatorNote) =>
    (validTime(left.dueAtUtc) ?? Number.MAX_SAFE_INTEGER) -
    (validTime(right.dueAtUtc) ?? Number.MAX_SAFE_INTEGER);
  buckets.overdue.sort(dueSort);
  buckets.today.sort(dueSort);
  buckets.upcoming.sort(dueSort);
  buckets.noReminder.sort(
    (left, right) => (validTime(right.updatedAt) ?? 0) - (validTime(left.updatedAt) ?? 0)
  );
  buckets.completed.sort(
    (left, right) => (validTime(right.completedAt) ?? 0) - (validTime(left.completedAt) ?? 0)
  );

  const order: OperatorNoteSectionKind[] = [
    "overdue",
    "today",
    "upcoming",
    "noReminder",
    "completed",
  ];
  return order
    .filter((kind) => buckets[kind].length > 0)
    .map((kind) => ({
      kind,
      label: SECTION_LABELS[kind],
      notes: buckets[kind],
    }));
}
