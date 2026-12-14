import { act, create, type ReactTestInstance, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import fixture from "../../tests/contract/my_day_summary.json";
import account from "../../tests/contract/account.json";
import { useAccountStore } from "../store/accountStore";
import type { MyDaySummary } from "../types";
import { MyDayPage } from "./MyDayPage";

const { getSummary, openWindow, listen } = vi.hoisted(() => ({
  getSummary: vi.fn(), openWindow: vi.fn(), listen: vi.fn(),
}));
vi.mock("../utils/api", () => ({ myDayApi: { getSummary }, notesApi: { openWindow } }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));

let page: ReactTestRenderer;
const handlers = new Map<string, () => void>();
const content = (node: ReactTestInstance): string =>
  node.children.map(child => typeof child === "string" ? child : content(child)).join("");

function click(label: string) {
  const button = page.root.findAllByType("button").find(item => content(item).trim().startsWith(label));
  expect(button, label).toBeDefined();
  button!.props.onClick();
}

async function mount() {
  await act(async () => { page = create(<MyDayPage />); });
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(fixture.asOfMs);
  vi.stubGlobal("window", Object.assign(new EventTarget(), { setInterval, clearInterval }));
  vi.resetAllMocks();
  handlers.clear();
  listen.mockImplementation(async (topic, fn) => {
    handlers.set(topic, fn);
    return () => handlers.delete(topic);
  });
  getSummary.mockResolvedValue(fixture);
  useAccountStore.setState({
    accounts: [{ ...account, id: "test-account", transport: "udp", srtp: "disabled", registrationStatus: "registered" }],
    selectedAccountId: null,
  });
});

afterEach(() => {
  act(() => page?.unmount());
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("My Day", () => {
  it("keeps an empty profile usable offline and reconciles on wake", async () => {
    useAccountStore.setState({ accounts: [] });
    const emptyCalls = {
      answered: 0, autoAnswers: 0, manualAnswers: 0, missed: 0, declined: 0,
      outgoing: 0, connected: 0, talkSecs: 0, longestSecs: 0, timedAnswers: 0,
      withinTenSecs: 0, medianAnswerMs: null,
    };
    getSummary.mockResolvedValueOnce({
      ...fixture, sessions: [], hourly: Array(24).fill(0), calls: emptyCalls, previousCalls: emptyCalls,
      reminders: { scheduled: 0, completed: 0, overdue: 0, nextDueMs: null },
    });
    await mount();
    expect(content(page.root)).toContain("No completed calls in this period.");
    expect(content(page.root)).toContain("No timed manual answers yet");
    expect(content(page.root)).toContain("Paused");
    expect(page.root.findAllByType("option")).toHaveLength(1);
    vi.setSystemTime(fixture.asOfMs + 120_000);
    await act(async () => { vi.advanceTimersByTime(1000); });
    expect(getSummary).toHaveBeenCalledTimes(2);
    expect(content(page.root)).toContain("Live");
  });

  it("filters without changing registration, compares results and opens Notes", async () => {
    await mount();
    expect(getSummary).toHaveBeenCalledWith("today", null);
    expect(content(page.root)).toContain("Calls by hour");
    await act(async () => { click("Calls by hour"); });
    expect(page.root.findByType("ul").findAllByType("li").map(content)).toEqual([
      "09:00 · 4 calls", "10:00 · 3 calls", "11:00 · 2 calls",
    ]);
    expect(content(page.root)).toContain("02:00:00");
    await act(async () => { click("2 sessions"); });
    expect(content(page.root.findByType("ol"))).toContain("Now");
    await act(async () => { click("7 days"); });
    await act(async () => { page.root.findByType("select").props.onChange({ target: { value: "test-account" } }); });
    expect(getSummary).toHaveBeenLastCalledWith("last7", "test-account");
    expect(useAccountStore.getState().selectedAccountId).toBeNull();
    await act(async () => { click("Calls"); });
    const rate = page.root.findAllByType("tr").find(row => content(row).startsWith("Answer rate"));
    expect(rate?.findAllByType("td").map(content)).toEqual(["67%", "100%"]);
    await act(async () => { click("Reminders"); });
    expect(content(page.root)).toContain("Only reminders linked to this account");
    openWindow.mockRejectedValueOnce(new Error("private"));
    await act(async () => { click("Open Notes"); });
    expect(content(page.root)).toContain("Couldn’t open Notes");
    await act(async () => { click("Open Notes"); });
    expect(openWindow).toHaveBeenCalledTimes(2);
    expect(content(page.root)).not.toContain("Couldn’t open Notes");
  });

  it("does not publish a delayed response after a filter switch", async () => {
    let finish!: (data: MyDaySummary) => void;
    getSummary.mockReturnValueOnce(new Promise<MyDaySummary>(resolve => { finish = resolve; }));
    await mount();
    expect(content(page.root)).toContain("Loading your activity");
    await act(async () => { click("30 days"); });
    expect(getSummary).toHaveBeenLastCalledWith("last30", null);
    await act(async () => { finish({ ...fixture, sessions: [] }); });
    expect(content(page.root)).toContain("Live");
  });

  it("coalesces invalidations during a read and drops the outdated snapshot", async () => {
    let finish!: (data: MyDaySummary) => void;
    let finishNext!: (data: MyDaySummary) => void;
    getSummary
      .mockReturnValueOnce(new Promise<MyDaySummary>(resolve => { finish = resolve; }))
      .mockReturnValueOnce(new Promise<MyDaySummary>(resolve => { finishNext = resolve; }));
    await mount();
    await act(async () => {
      handlers.get("operator-reminders-due")!();
      handlers.get("operator-notes-changed")!();
      handlers.get("call-history-updated")!();
    });
    expect(getSummary).toHaveBeenCalledOnce();
    await act(async () => { finish({ ...fixture, sessions: [] }); });
    expect(getSummary).toHaveBeenCalledTimes(2);
    expect(content(page.root)).toContain("Loading your activity");
    await act(async () => { finishNext(fixture); });
    expect(content(page.root)).toContain("Live");
    expect(getSummary).toHaveBeenCalledTimes(2);
  });

  it("reattaches after subscription failure and refreshes a corrected SIP state", async () => {
    listen.mockResolvedValueOnce(vi.fn()).mockRejectedValueOnce(new Error("private"));
    await mount();
    expect(getSummary).not.toHaveBeenCalled();
    expect(content(page.root)).not.toContain("private");
    await act(async () => { click("Try again"); });
    expect(handlers.size).toBe(4);
    await act(async () => { vi.advanceTimersByTime(2000); });
    expect(content(page.root)).toContain("02:00:02");
    getSummary.mockResolvedValueOnce({ ...fixture, sessions: [] });
    await act(async () => { handlers.get("my-day-changed")!(); });
    expect(content(page.root)).toContain("Paused");
    await act(async () => { handlers.get("call-history-updated")!(); });
    expect(content(page.root)).toContain("Live");
    act(() => page.unmount());
    expect(handlers.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("catches up after a failed read, midnight and focus without polling every tick", async () => {
    getSummary.mockRejectedValueOnce(new Error("private"));
    await mount();
    expect(content(page.root)).toContain("Try again");
    await act(async () => { click("Try again"); });
    vi.setSystemTime(fixture.refreshAtMs - 1000);
    await act(async () => { click("Yesterday"); });
    getSummary.mockResolvedValue({ ...fixture, refreshAtMs: fixture.refreshAtMs + 86_400_000 });
    await act(async () => { vi.advanceTimersByTime(1000); });
    expect(getSummary).toHaveBeenCalledTimes(4);
    expect(getSummary).toHaveBeenLastCalledWith("yesterday", null);
    await act(async () => { vi.advanceTimersByTime(3000); });
    expect(getSummary).toHaveBeenCalledTimes(4);
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(getSummary).toHaveBeenCalledTimes(5);
  });

  it("disposes a late subscription without starting a read or timer", async () => {
    const off = vi.fn();
    let attach!: (fn: () => void) => void;
    listen.mockReturnValueOnce(new Promise<() => void>(resolve => { attach = resolve; }));
    await mount();
    act(() => page.unmount());
    await act(async () => { attach(off); });
    expect(off).toHaveBeenCalledOnce();
    expect(getSummary).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });
});
