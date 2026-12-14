import { describe, expect, it } from "vitest";
import { getNotesButtonCopy } from "./notesButtonCopy";

describe("Notes title-bar button copy", () => {
  it("describes the toggle action for closed and open windows", () => {
    expect(getNotesButtonCopy(0, false, false, false)).toEqual({
      title: "Notes & reminders",
      ariaLabel: "Open Notes and reminders",
    });
    expect(getNotesButtonCopy(0, false, false, true)).toEqual({
      title: "Close Notes & reminders",
      ariaLabel: "Close Notes and reminders",
    });
  });

  it("keeps reminder status in the accessible toggle label", () => {
    expect(getNotesButtonCopy(2, false, false, true)).toEqual({
      title: "Close Notes; 2 due reminders",
      ariaLabel: "Close Notes, 2 due reminders",
    });
  });

  it("preserves the current toggle action when reminder status is unavailable", () => {
    expect(getNotesButtonCopy(0, false, true, false)).toEqual({
      title: "Open Notes; reminder status unavailable",
      ariaLabel: "Open Notes; reminder status unavailable",
    });
  });
});
