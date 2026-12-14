import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CallRecord } from "../types";

const { getHistory, listen } = vi.hoisted(() => ({ getHistory: vi.fn(), listen: vi.fn() }));
vi.mock("../utils/api", () => ({ callApi: { getHistory } }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));
import { useCallHistory } from "./useCallHistory";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function record(id: string): CallRecord {
  return { id, remoteName: "Synthetic", remoteNumber: "1001", callType: "incoming", durationSecs: 1, startedAt: "2026-11-01T00:00:00Z", accountId: "test" };
}
let current: ReturnType<typeof useCallHistory>;
let renderer: ReactTestRenderer | undefined;
function Harness() { current = useCallHistory(); return null; }
async function mount() { await act(async () => { renderer = create(<Harness />); }); }
afterEach(() => { if (renderer) act(() => renderer?.unmount()); renderer = undefined; });
beforeEach(() => { vi.clearAllMocks(); listen.mockResolvedValue(vi.fn()); });

describe("committed call history refresh", () => {
  it("ignores an older request after a commit triggers a newer refresh", async () => {
    const older = deferred<CallRecord[]>(); const newer = deferred<CallRecord[]>();
    getHistory.mockReturnValueOnce(older.promise).mockReturnValueOnce(newer.promise);
    await mount();
    expect(listen).toHaveBeenCalledWith("call-history-updated", expect.any(Function));
    await act(async () => { listen.mock.calls[0][1](); });
    await act(async () => { newer.resolve([record("new")]); });
    await act(async () => { older.resolve([record("old")]); });
    expect(current.records.map(row => row.id)).toEqual(["new"]);
  });
  it("keeps existing rows on refresh failure and permits retry", async () => {
    getHistory.mockResolvedValueOnce([record("kept")]).mockRejectedValueOnce(new Error("private storage error")).mockResolvedValueOnce([record("retried")]);
    await mount();
    await act(async () => { await current.refresh(); });
    expect(current.records[0].id).toBe("kept");
    expect(current.error).toBe("Call history could not be loaded.");
    await act(async () => { await current.refresh(); });
    expect(current.error).toBeNull(); expect(current.records[0].id).toBe("retried");
  });
  it("disposes a listener which finishes attaching after unmount", async () => {
    const registration = deferred<() => void>(); const stop = vi.fn();
    listen.mockReturnValueOnce(registration.promise);
    await mount(); act(() => renderer?.unmount()); renderer = undefined;
    await act(async () => { registration.resolve(stop); });
    expect(stop).toHaveBeenCalledOnce(); expect(getHistory).not.toHaveBeenCalled();
  });
  it("invalidates pending reads before local deletion state is published", async () => {
    const pending = deferred<CallRecord[]>(); getHistory.mockReturnValueOnce(pending.promise);
    await mount(); act(() => { current.invalidate(); current.setRecords([]); });
    await act(async () => { pending.resolve([record("deleted")]); });
    expect(current.records).toEqual([]);
  });
});
