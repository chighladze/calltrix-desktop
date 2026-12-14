import { describe, expect, it, vi } from "vitest";
vi.mock("./api", () => ({ diagnosticsApi: { recordEvent: vi.fn(async () => "queued") } }));
import { createRuntimeErrorReporter, installRuntimeErrorHandlers, reportRuntimeError, safeErrorKind, subscribeLocalRuntimeErrors } from "./runtimeErrors";

describe("safe local runtime errors", () => {
  it("captures synchronous and async errors and removes listeners", () => {
    const target = new EventTarget();
    const submit = vi.fn();
    const cleanup = installRuntimeErrorHandlers(target as unknown as Window, createRuntimeErrorReporter(submit));
    const sync = Object.assign(new Event("error", { cancelable: true }), { error: new TypeError("password=private 12025550104"), lineno: 42, colno: 3, filename: "https://private/?token=secret" });
    const async = Object.assign(new Event("unhandledrejection", { cancelable: true }), { reason: "private SIP/SDP/token" });
    target.dispatchEvent(sync); target.dispatchEvent(async);
    expect(sync.defaultPrevented).toBe(true); expect(async.defaultPrevented).toBe(true);
    expect(submit.mock.calls.map(([input]) => input.runtime)).toEqual([
      { phase: "runtime_error", errorKind: "type_error", line: 42, column: 3 },
      { phase: "unhandled_rejection", errorKind: "other", line: null, column: null },
    ]);
    expect(JSON.stringify(submit.mock.calls)).not.toMatch(/private|secret|1202555|SIP|SDP/);
    cleanup(); target.dispatchEvent(new Event("error")); expect(submit).toHaveBeenCalledTimes(2);
  });
  it("does not read messages/stacks/getters and handles hostile proxies", () => {
    const access = vi.fn(() => { throw new Error("private"); });
    const reason = Object.defineProperties({}, { message: { get: access }, name: { get: access }, stack: { get: access } });
    expect(safeErrorKind(reason)).toBe("other"); expect(access).not.toHaveBeenCalled();
    expect(safeErrorKind(new Proxy({}, { getPrototypeOf: access }))).toBe("other");
  });
  it("bounds and deduplicates floods without logging its own failure", async () => {
    let time = 0; const submit = vi.fn(async () => { throw new Error("IPC private failure"); });
    const report = createRuntimeErrorReporter(submit, () => time);
    const error = new RangeError("private");
    report("runtime_error", error, -1, 1000001); report("render_error", error);
    expect(submit).toHaveBeenCalledTimes(1);
    report("runtime_error", new RangeError("private")); expect(submit).toHaveBeenCalledTimes(1);
    time = 5000; report("runtime_error", new RangeError("private")); expect(submit).toHaveBeenCalledTimes(2);
    await Promise.resolve();
    expect(() => createRuntimeErrorReporter(() => { throw new Error("private"); })("runtime_error", null)).not.toThrow();
  });
  it("reports a reused error again after the duplicate window expires", () => {
    let time = 0;
    const submit = vi.fn();
    const report = createRuntimeErrorReporter(submit, () => time);
    const error = new TypeError("private recurring error");
    report("runtime_error", error);
    time = 4_999; report("render_error", error);
    expect(submit).toHaveBeenCalledOnce();
    time = 5_000; report("runtime_error", error);
    expect(submit).toHaveBeenCalledTimes(2);
    expect(JSON.stringify(submit.mock.calls)).not.toContain("private");
  });
  it("makes sanitized global errors visible to a local subscriber and cleans up", () => {
    const listener = vi.fn();
    const unsubscribe = subscribeLocalRuntimeErrors(listener);
    const before = listener.mock.calls.length;
    reportRuntimeError("bootstrap_error", new URIError("password=secret 12025550104"));
    expect(listener).toHaveBeenCalledTimes(before + 1);
    expect(listener.mock.lastCall?.[0]).toEqual({
      runtime: { phase: "bootstrap_error", errorKind: "uri_error", line: null, column: null },
    });
    expect(JSON.stringify(listener.mock.calls)).not.toMatch(/password|secret|1202555/);
    unsubscribe();
    reportRuntimeError("render_error", new SyntaxError("private"));
    expect(listener).toHaveBeenCalledTimes(before + 1);
  });
});
