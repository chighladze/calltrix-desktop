import { describe, expect, it } from "vitest";
import { getOperatorNotePreview } from "./operatorNotePreview";

describe("operator note preview", () => {
  it("keeps short notes intact", () => {
    expect(getOperatorNotePreview("Short follow-up.", 40)).toEqual({
      text: "Short follow-up.",
      truncated: false,
    });
  });

  it("truncates long notes near a word boundary", () => {
    const preview = getOperatorNotePreview(
      "Call the synthetic customer about the order status tomorrow morning.",
      40,
    );

    expect(preview.truncated).toBe(true);
    expect(preview.text.length).toBeLessThanOrEqual(40);
    expect(preview.text.endsWith(" ")).toBe(false);
  });

  it("does not split Unicode surrogate pairs", () => {
    const preview = getOperatorNotePreview("😀😀😀😀", 3);
    expect(Array.from(preview.text)).toHaveLength(3);
    expect(preview.truncated).toBe(true);
  });
});
