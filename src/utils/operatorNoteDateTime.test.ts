import { describe, expect, it } from "vitest";
import {
  localDateTimeToUtc,
  utcToLocalDateTime,
} from "./operatorNoteDateTime";

describe("operator note local reminder time", () => {
  it("round-trips a valid local date and time through UTC", () => {
    const now = new Date(2020, 0, 1);
    const result = localDateTimeToUtc("2030-06-15", "14:25", now);

    expect(result.error).toBeNull();
    expect(result.value).not.toBeNull();
    expect(utcToLocalDateTime(result.value)).toEqual({
      date: "2030-06-15",
      time: "14:25",
    });
  });

  it("rejects malformed calendar values instead of normalizing them", () => {
    const result = localDateTimeToUtc(
      "2030-02-31",
      "10:00",
      new Date(2020, 0, 1),
    );

    expect(result.value).toBeNull();
    expect(result.error).toBe("That local time does not exist. Choose another time.");
  });

  it("rejects reminder times that are not in the future", () => {
    const now = new Date(2030, 5, 15, 14, 25);
    const result = localDateTimeToUtc("2030-06-15", "14:25", now);

    expect(result.value).toBeNull();
    expect(result.error).toBe("Choose a reminder time in the future.");
  });
});
