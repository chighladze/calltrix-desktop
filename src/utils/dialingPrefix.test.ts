import { describe, expect, it } from "vitest";
import {
  DIALING_PREFIX_CHARACTERS_ERROR,
  DIALING_PREFIX_LENGTH_ERROR,
  getDialingPrefixBackendError,
  getDialingPrefixValidationError,
  normalizeDialingPrefix,
  normalizeDialingPrefixField,
} from "./dialingPrefix";

describe("per-account dialing prefix", () => {
  it("accepts and trims the backend-supported forms", () => {
    for (const value of ["", "0", "*9", "#8", "+", "+44", "  9  "]) {
      expect(getDialingPrefixValidationError(value), value).toBeNull();
    }
    expect(normalizeDialingPrefix("  9  ")).toBe("9");
    expect(normalizeDialingPrefix("   ")).toBe("");
    expect(
      normalizeDialingPrefixField({ label: "Account A", dialingPrefix: " 9 " }),
    ).toEqual({ label: "Account A", dialingPrefix: "9" });
    expect(normalizeDialingPrefixField({ dialingPrefix: "   " })).toEqual({
      dialingPrefix: "",
    });
  });

  it("rejects plus placement, whitespace, Unicode digits, controls, and length", () => {
    for (const value of ["0+", "+*9", "0 9", "\u0660", "0\r\n9"]) {
      expect(getDialingPrefixValidationError(value), value).toBe(
        DIALING_PREFIX_CHARACTERS_ERROR,
      );
    }
    expect(getDialingPrefixValidationError("1".repeat(17))).toBe(
      DIALING_PREFIX_LENGTH_ERROR,
    );
  });

  it("maps backend validation without exposing raw IPC text", () => {
    expect(getDialingPrefixBackendError("Dialing prefix is too long")).toBe(
      DIALING_PREFIX_LENGTH_ERROR,
    );
    expect(
      getDialingPrefixBackendError(
        "Dialing prefix contains unsupported characters",
      ),
    ).toBe(DIALING_PREFIX_CHARACTERS_ERROR);
    expect(getDialingPrefixBackendError("Another account error")).toBeNull();
  });
});
