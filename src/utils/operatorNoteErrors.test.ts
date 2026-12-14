import { describe, expect, it } from "vitest";
import { getOperatorNoteSaveError } from "./operatorNoteErrors";

describe("operator note save errors", () => {
  it("maps the stable storage quota error to recovery guidance", () => {
    expect(
      getOperatorNoteSaveError("Operator note storage quota reached"),
    ).toBe("Note storage is full. Delete completed notes, then try again.");
    expect(
      getOperatorNoteSaveError(
        new Error("Operator note storage quota reached"),
      ),
    ).toBe("Note storage is full. Delete completed notes, then try again.");
  });

  it("does not expose arbitrary backend error text", () => {
    expect(getOperatorNoteSaveError("database path C:\\private\\notes.db")).toBe(
      "Could not save the note. Your draft is still here.",
    );
    expect(getOperatorNoteSaveError({ message: "sensitive detail" })).toBe(
      "Could not save the note. Your draft is still here.",
    );
  });
});
