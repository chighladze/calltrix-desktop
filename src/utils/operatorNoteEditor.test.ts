import { describe, expect, it } from "vitest";
import {
  isOperatorNoteDraftDirty,
  type OperatorNoteDraftSnapshot,
} from "./operatorNoteEditor";

const initial: OperatorNoteDraftSnapshot = {
  body: "Call back about the synthetic order.",
  reminderEnabled: true,
  dateValue: "2030-06-15",
  timeValue: "14:30",
};

describe("operator note editor dirty state", () => {
  it("keeps an unchanged draft clean", () => {
    expect(isOperatorNoteDraftDirty(initial, { ...initial })).toBe(false);
  });

  it("detects note and reminder edits", () => {
    expect(
      isOperatorNoteDraftDirty(initial, { ...initial, body: `${initial.body} Soon.` }),
    ).toBe(true);
    expect(
      isOperatorNoteDraftDirty(initial, {
        ...initial,
        reminderEnabled: false,
      }),
    ).toBe(true);
    expect(
      isOperatorNoteDraftDirty(initial, {
        ...initial,
        timeValue: "14:35",
      }),
    ).toBe(true);
  });
});
