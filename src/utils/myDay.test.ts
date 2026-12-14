import { describe, expect, it } from "vitest";
import summary from "../../tests/contract/my_day_summary.json";
import mainCapability from "../../src-tauri/capabilities/default.json";
import incomingCapability from "../../src-tauri/capabilities/incoming-call.json";
import notesCapability from "../../src-tauri/capabilities/notes.json";
import mainCommands from "../../src-tauri/permissions/main-commands.toml?raw";
import incomingCommands from "../../src-tauri/permissions/incoming-call-commands.toml?raw";
import notesCommands from "../../src-tauri/permissions/notes-commands.toml?raw";
import { callMetrics, dateRange, elapsed, onlineActivity, sessionTime } from "./myDay";

it("only grants the local activity summary to the main window", () => {
  expect(mainCapability.windows).toEqual(["main"]);
  expect(mainCapability.permissions).toContain("main-commands");
  expect(mainCommands).toContain('"get_my_day"');
  for (const capability of [notesCapability, incomingCapability]) {
    expect(capability.permissions).not.toContain("main-commands");
    expect(capability.permissions).not.toContain("allow-get-my-day");
  }
  for (const commands of [notesCommands, incomingCommands]) {
    expect(commands).not.toContain('"get_my_day"');
  }
});

describe("My Day presentation", () => {
  it("uses local calendar dates with an exclusive end and the selected clock format", () => {
    const start = new Date(2026, 11, 31).getTime();
    expect(dateRange(start, new Date(2027, 0, 1).getTime())).toBe("31 Dec");
    expect(dateRange(start, new Date(2027, 0, 7).getTime())).toBe("31 Dec – 6 Jan");
    const instant = new Date(2026, 11, 31, 15, 4, 9).getTime();
    expect(sessionTime(instant, "24h")).toBe("15:04:09");
    expect(sessionTime(instant, "12h")).toBe("3:04:09 PM");
  });

  it("counts overlapping sessions once and only advances the open interval", () => {
    const data = {
      startMs: 0, endMs: 100_000, asOfMs: 40_000,
      sessions: [
        { startMs: -1_000, endMs: 10_000 },
        { startMs: 2_000, endMs: 9_000 },
        { startMs: 8_000, endMs: 15_000 },
        { startMs: 30_000, endMs: null },
      ],
    };
    expect(onlineActivity(data, 45_000)).toMatchObject({ totalMs: 30_000, live: true, marker: 45 });
    expect(onlineActivity(data, 20_000)).toMatchObject({ totalMs: 25_000, live: true, marker: 40 });
    const closed = { ...data, sessions: data.sessions.slice(0, 3) };
    expect(onlineActivity(closed, 50_000)).toMatchObject({ totalMs: 15_000, live: false });
    expect(onlineActivity({ ...data, sessions: [] }, 50_000)).toMatchObject({ totalMs: 0, live: false });
  });

  it.each([23, 25, 720])("stops the display at the native end of a %i-hour period", hours => {
    const endMs = hours * 3_600_000;
    const result = onlineActivity({
      startMs: 0, endMs, asOfMs: 1, sessions: [{ startMs: 0, endMs: null }],
    }, endMs + 5000);
    expect(result).toMatchObject({ totalMs: endMs, live: false, marker: 100 });
    expect(elapsed(result.totalMs / 1000, true)).toBe(`${hours}:00:00`);
  });

  it("uses all inbound attempts for answer rate, connected calls for talk time and timed manual answers for speed", () => {
    const metrics = callMetrics({ ...summary.calls, answered: 7, manualAnswers: 4 });
    expect(metrics).toEqual({
      incoming: 9, unknown: 2, answerRate: "78%", successRate: "67%",
      average: "01:20", longest: "04:00", withinTen: "67%", median: "9.5s",
    });
    expect(callMetrics(summary.previousCalls)).toMatchObject({ withinTen: "—", median: "—" });
  });

  it("distinguishes no observations from measured zero", () => {
    const empty = {
      answered: 0, autoAnswers: 0, manualAnswers: 0, missed: 0, declined: 0,
      outgoing: 0, connected: 0, talkSecs: 0, longestSecs: 0,
      timedAnswers: 0, withinTenSecs: 0, medianAnswerMs: null,
    };
    expect(callMetrics(empty)).toMatchObject({
      answerRate: "—", successRate: "—", average: "—", longest: "—", withinTen: "—", median: "—",
    });
    expect(callMetrics({ ...empty, outgoing: 1, declined: 1 })).toMatchObject({
      answerRate: "0%", successRate: "0%",
    });
    expect(callMetrics({ ...empty, answered: 1, manualAnswers: 1, timedAnswers: 1, withinTenSecs: 1, medianAnswerMs: 0 }))
      .toMatchObject({ average: "00:00", longest: "00:00", withinTen: "100%", median: "0.0s" });
  });
});
