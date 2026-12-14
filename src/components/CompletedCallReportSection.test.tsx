import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import fixture from "../../tests/contract/completed_call_report.json";
import type { CompletedCallReport } from "../types";
import { callApi } from "../utils/api";
import { CompletedCallReportSection } from "./CompletedCallReportSection";

vi.mock("../utils/api", () => ({
  callApi: { getCompletedCallReport: vi.fn(), exportCompletedCallReport: vi.fn() },
}));

const read = vi.mocked(callApi.getCompletedCallReport);
const save = vi.mocked(callApi.exportCompletedCallReport);
const report: CompletedCallReport = {
  ...fixture,
  schemaVersion: 2,
  direction: "incoming",
  endReason: "remoteBye",
  answerSource: "incomingWindow",
  endSource: "remotePeer",
  furthestStage: "answerAcknowledged",
  answerAck: "received",
  media: fixture.media.map(sample => ({ ...sample, issues: ["noIncomingRtp"] })),
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(accept => { resolve = accept; });
  return { resolve, promise };
}

let renderer: ReactTestRenderer;
function mount(id = report.reportId) {
  act(() => { renderer = create(<CompletedCallReportSection recordId={id} />); });
}
function text() { return JSON.stringify(renderer.toJSON()); }
function button(label: string) {
  return renderer.root.findAllByType("button").find(item => item.children.includes(label))!;
}
async function show() {
  await act(async () => { button("View call report").props.onClick(); });
}

function phaseValues(label: string) {
  const rows = renderer.root.findAllByType("tbody").flatMap(body => body.findAllByType("tr"));
  const row = rows.find(item => item.findByType("th").children.includes(label));
  return row?.findAllByType("td").map(cell => cell.children.join(""));
}

beforeEach(() => { read.mockReset(); save.mockReset(); });
afterEach(() => { act(() => renderer?.unmount()); });

describe("completed call report in history", () => {
  it("fetches only on request, distinguishes a remote SIP hangup and exposes audio evidence", async () => {
    const pending = deferred<CompletedCallReport>();
    read.mockReturnValueOnce(pending.promise);
    mount();
    expect(read).not.toHaveBeenCalled();
    expect(button("View call report").props["aria-expanded"]).toBe(false);
    await show();
    expect(read).toHaveBeenCalledTimes(1);
    expect(read).toHaveBeenCalledWith(report.reportId);
    expect(text()).toContain("Loading call report");
    await act(async () => { pending.resolve(report); });
    expect(text()).toContain("Received a SIP hangup (BYE)");
    expect(text()).toContain("Answer ACK");
    expect(text()).toContain("Incoming call window");
    expect(text()).toContain("Remote SIP peer");
    expect(text()).toContain("Answer acknowledged (SIP ACK)");
    expect(phaseValues("Before answer")).toEqual(["0", "0", "0"]);
    expect(phaseValues("After answer")).toEqual(["210", "500", "2"]);
    expect(phaseValues("At answer")).toEqual(["Expected", "Expected"]);
    expect(phaseValues("First packet")).toEqual(["84 ms", "12 ms"]);
    expect(phaseValues("Packets in first 3 s")).toEqual(["146", "150"]);
    expect(text()).toContain("10 s");
    expect(text()).toContain("No incoming audio packets");
    expect(text()).toContain("Final audio sample");
    expect(text()).toContain("2030-06-15 12:00:12.000 UTC");
    expect(text()).toContain(report.buildId);
    act(() => button("Hide call report").props.onClick());
    await show();
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("distinguishes a zero delay, an absent packet and disabled transmission on a short call", async () => {
    read.mockResolvedValue({ ...report, media: [], rtpPhases: null, rtpStartup: {
      connectedDurationMs: 820, rxExpected: true, txExpected: false, firstRxMs: 0, firstTxMs: null,
      rxPacketsFirst3s: 40, txPacketsFirst3s: 0,
    } });
    mount();
    await show();
    expect(phaseValues("At answer")).toEqual(["Expected", "Not expected"]);
    expect(phaseValues("First packet")).toEqual(["0 ms", "Not observed"]);
    expect(phaseValues("Packets in 820 ms")).toEqual(["40", "0"]);
    expect(text()).not.toContain("Packets in first 3 s");
    expect(text()).not.toContain("No audio measurements");
  });

  it("keeps a first packet beyond the initial window and the original negotiated directions", async () => {
    read.mockResolvedValue({ ...report, rtpStartup: {
      ...fixture.rtpStartup, rxExpected: false, firstRxMs: 4100, rxPacketsFirst3s: 0,
      firstTxMs: null, txPacketsFirst3s: 0,
    } });
    mount();
    await show();
    expect(phaseValues("At answer")).toEqual(["Not expected", "Expected"]);
    expect(phaseValues("First packet")).toEqual(["4100 ms", "Not observed"]);
    expect(phaseValues("Packets in first 3 s")).toEqual(["0", "0"]);
  });

  it("keeps older version 2 reports readable without inventing startup values", async () => {
    const older = { ...report };
    delete older.rtpStartup;
    older.rtpPhases = {
      beforeAnswer: { rxPackets: 10, txPackets: 20, networkGapFrames: 0 },
      afterAnswer: { rxPackets: 200, txPackets: 480, networkGapFrames: 2 },
    };
    read.mockResolvedValue(older);
    mount();
    await show();
    expect(text()).not.toContain("RTP after answer");
    expect(text()).not.toContain("Connected duration");
    expect(phaseValues("Before answer")).toEqual(["10", "20", "0"]);
    expect(phaseValues("After answer")).toEqual(["200", "480", "2"]);
  });

  it("offers retry after lookup failure and distinguishes older calls with no saved report", async () => {
    read.mockRejectedValueOnce(new Error("private failure detail")).mockResolvedValueOnce(null);
    mount();
    await show();
    expect(text()).toContain("Could not load this call report");
    expect(text()).not.toContain("private failure detail");
    await act(async () => { button("Retry").props.onClick(); });
    expect(text()).toContain("No report was saved");
    expect(button("Export report as JSON")).toBeUndefined();
    expect(save).not.toHaveBeenCalled();
  });

  it("ignores a late lookup from another history row and distinguishes missing observations", async () => {
    const first = deferred<CompletedCallReport>();
    const next: CompletedCallReport = { ...report, media: [], connectedAt: null, buildId: null, buildRevision: null,
      answerSource: null, furthestStage: "proceeding", rtpStartup: null, rtpPhases: { beforeAnswer: null, afterAnswer: null },
      answerAck: "notExpected", endReason: "sipFailure", sipStatus: 486 };
    read.mockReturnValueOnce(first.promise).mockResolvedValueOnce(next);
    mount();
    await show();
    await act(async () => { renderer.update(<CompletedCallReportSection recordId="another" />); });
    await act(async () => { first.resolve(report); });
    expect(phaseValues("Before answer")).toEqual(["No measurements"]);
    expect(phaseValues("After answer")).toEqual(["Call did not connect"]);
    expect(text()).toContain("Provisional SIP response received");
    expect(text()).not.toContain("RTP after answer");
    expect(text()).toContain("SIP request failed");
    expect(text()).toContain("486");
    expect(text()).toContain("Unavailable");
    expect(text()).not.toContain("No incoming audio packets");
  });

  it("keeps early RTP on unanswered calls and displays an observed zero distinctly", async () => {
    read.mockResolvedValue({ ...report, connectedAt: null, endReason: "localHangup", answerAck: "notExpected",
      answerSource: null, endSource: "mainWindow", furthestStage: "earlyMedia", media: [], rtpStartup: null,
      rtpPhases: { beforeAnswer: { rxPackets: 30, txPackets: 0, networkGapFrames: 0 }, afterAnswer: null } });
    mount();
    await show();
    expect(text()).toContain("Early audio negotiated");
    expect(phaseValues("Before answer")).toEqual(["30", "0", "0"]);
    expect(phaseValues("After answer")).toEqual(["Call did not connect"]);
    expect(text()).not.toContain("Received a SIP hangup");
  });

  it("distinguishes unmeasured RTP from zero after a confirmed connection", async () => {
    read.mockResolvedValue({ ...report, answerSource: "autoAnswer", furthestStage: "connected", media: [], rtpStartup: null,
      rtpPhases: { beforeAnswer: null, afterAnswer: null } });
    mount();
    await show();
    expect(phaseValues("After answer")).toEqual(["No measurements"]);
    expect(text()).toContain("Auto-answer");
  });

  it("keeps whole-call totals and labels unavailable diagnostics in a version 1 report", async () => {
    const legacy = { ...report, schemaVersion: 1 as const };
    delete legacy.answerSource;
    delete legacy.endSource;
    delete legacy.furthestStage;
    delete legacy.rtpPhases;
    delete legacy.rtpStartup;
    read.mockResolvedValue(legacy);
    mount();
    await show();
    expect(text()).toContain("RTP packets (cumulative)");
    expect(text()).toContain("This older report");
    expect(text()).toContain("210");
    expect(text()).not.toContain("RTP by call phase");
    expect(text()).not.toContain("RTP after answer");
    expect(text()).not.toContain("Before answer");
  });

  it("retains intermittent issues and marks when earlier samples or final measurements are missing", async () => {
    const last = { ...report.media[0], finalSample: false, elapsedMs: 20000, issues: [] };
    read.mockResolvedValueOnce({ ...report, media: [{ ...report.media[0], finalSample: false }, last], mediaTruncated: true });
    mount();
    await show();
    expect(text()).toContain("Last available audio sample");
    expect(text()).toContain("No incoming audio packets");
    expect(text()).toContain("+12s");
    expect(text()).toContain("+20s");
    expect(text()).toContain("Only the most recent audio samples");
  });

  it("exports once per click, supports retry and clears the prior export when changing rows", async () => {
    read.mockResolvedValue(report);
    save.mockRejectedValueOnce("private filesystem detail");
    mount();
    await show();
    await act(async () => { button("Export report as JSON").props.onClick(); });
    expect(text()).toContain("Could not save this report");
    expect(text()).not.toContain("private filesystem detail");
    const pending = deferred<string>();
    save.mockReturnValueOnce(pending.promise);
    const exportButton = button("Export report as JSON");
    act(() => { exportButton.props.onClick(); exportButton.props.onClick(); });
    expect(save.mock.calls).toEqual([[report.reportId], [report.reportId]]);
    expect(button("Exporting…").props.disabled).toBe(true);
    await act(async () => { pending.resolve("local/synthetic-report.json"); });
    expect(text()).toContain("local/synthetic-report.json");
    await act(async () => { renderer.update(<CompletedCallReportSection recordId="different" />); });
    expect(text()).not.toContain("local/synthetic-report.json");
  });
});
