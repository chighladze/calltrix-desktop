import { createElement } from "react";
import { act, create, type ReactTestInstance, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useCallStore } from "../store/callStore";
import type { ActiveCall, IncomingCallStatus } from "../types";
import { callApi, settingsApi } from "../utils/api";
import { publishIncomingCallActionUpdate, subscribeToIncomingCallActionUpdates, type IncomingCallActionUpdate } from "../utils/incomingCallActionChannel";
import { CALL_ACTION_PENDING_TIMEOUT_MS } from "../utils/outgoingCall";
import { IncomingCallWindow, InlineIncomingCall } from "./IncomingCallWindow";

const desktop = vi.hoisted(() => ({
  close: vi.fn(async () => {}),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ close: desktop.close }),
}));

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function incomingCall(state: ActiveCall["state"] = "ringing"): ActiveCall {
  return {
    id: "77",
    callId: 77,
    remoteUri: "sip:caller@example.test",
    remoteName: "Synthetic Caller",
    remoteNumber: "***0077",
    direction: "incoming",
    state,
    startedAt: "2026-09-28T10:00:00.000Z",
    connectedAt: state === "connected" ? "2026-09-28T10:00:01.000Z" : null,
    durationSecs: 0,
    isMuted: false,
    isOnHold: false,
    isRecording: false,
    isEncrypted: false,
    inConference: false,
    localVideoEnabled: false,
    remoteOfferedVideo: false,
    videoNegotiated: false,
    accountId: "account-1",
  };
}

class TestCustomEvent<T> extends Event {
  detail: T;

  constructor(type: string, init?: CustomEventInit<T>) {
    super(type);
    this.detail = init?.detail as T;
  }
}

let renderer: ReactTestRenderer | undefined;

beforeEach(() => {
  vi.useFakeTimers();
  desktop.close.mockClear();
  const browserWindow = Object.assign(new EventTarget(), {
    location: { hash: "#/incoming-call?callId=77" },
    setTimeout,
    clearTimeout,
  });
  const localStorage = {
    getItem: vi.fn(() => null),
    setItem: vi.fn(),
    removeItem: vi.fn(),
  };
  vi.stubGlobal("window", browserWindow);
  vi.stubGlobal("CustomEvent", TestCustomEvent);
  vi.stubGlobal("localStorage", localStorage);
  vi.stubGlobal("BroadcastChannel", undefined);
  useCallStore.setState(useCallStore.getInitialState(), true);
  vi.spyOn(callApi, "getIncomingCallDetails").mockResolvedValue(incomingCall());
  vi.spyOn(callApi, "getIncomingCallStatus").mockResolvedValue({
    callId: 77,
    state: "ringing",
    direction: "incoming",
  });
  vi.spyOn(callApi, "getActiveCalls").mockRejectedValue(
    new Error("Incoming popup must not request the broad active-call list"),
  );
  vi.spyOn(callApi, "answer").mockResolvedValue();
  vi.spyOn(callApi, "hangup").mockResolvedValue();
  vi.spyOn(settingsApi, "getAnswerHotkey").mockResolvedValue("F3");
});

afterEach(async () => {
  await act(async () => {
    renderer?.unmount();
  });
  renderer = undefined;
  vi.clearAllTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

async function mountPopup() {
  await act(async () => {
    renderer = create(createElement(IncomingCallWindow));
    await Promise.resolve();
    await Promise.resolve();
  });
}

function button(label: string | RegExp): ReactTestInstance {
  const matches = renderer!.root.findAll(
    (node) =>
      node.type === "button" &&
      (typeof label === "string"
        ? node.props["aria-label"] === label || node.props.title === label
        : label.test(node.props["aria-label"] ?? node.props.title ?? "")),
  );
  expect(matches, `Button ${String(label)}`).toHaveLength(1);
  return matches[0];
}

async function mountInline(call: ActiveCall, existingAction?: IncomingCallActionUpdate) {
  useCallStore.setState({ activeCalls: [call] });
  await act(async () => {
    renderer = create(createElement(InlineIncomingCall, { call, existingAction }));
  });
}

it("distinguishes a local command from an update arriving through the storage fallback", () => {
  const receive = vi.fn();
  const stop = subscribeToIncomingCallActionUpdates(receive);
  const update = { callId: 77, action: "answer", phase: "pending" } as const;
  publishIncomingCallActionUpdate(update);
  const [key, newValue] = vi.mocked(localStorage.setItem).mock.calls[0];
  window.dispatchEvent(Object.assign(new Event("storage"), { key, newValue }));
  stop();
  expect(receive.mock.calls).toEqual([[update, "local"], [update, "channel"]]);
});

describe("incoming call controls in the main window", () => {
  const call = { ...incomingCall(), callId: 87, id: "87" };

  it("displays the supplied caller without opening a window or taking the main answer hotkey", async () => {
    await mountInline(call);
    expect(JSON.stringify(renderer!.toJSON())).toContain(call.remoteName);
    expect(renderer!.root.findAll(node => node.props.autoFocus === true)).toHaveLength(0);
    await act(async () => {
      window.dispatchEvent(Object.assign(new Event("keydown", { cancelable: true }), { key: "F3" }));
    });
    expect(callApi.answer).not.toHaveBeenCalled();
    expect(settingsApi.getAnswerHotkey).not.toHaveBeenCalled();
    expect(callApi.getIncomingCallDetails).not.toHaveBeenCalled();

    await act(async () => { button("Answer").props.onClick(); });
    expect(callApi.answer).toHaveBeenCalledWith(87, false, undefined, { microphoneMuted: false, speakerMuted: false });
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(renderer!.toJSON()).toBeNull();
    expect(desktop.close).not.toHaveBeenCalled();
  });

  it("keeps a slow Decline guarded in the main window until its outcome is known", async () => {
    const pending = deferred<void>();
    vi.mocked(callApi.hangup).mockReturnValueOnce(pending.promise);
    await mountInline(call);
    await act(async () => {
      button("Decline").props.onClick();
      button("Answer").props.onClick();
      await vi.advanceTimersByTimeAsync(CALL_ACTION_PENDING_TIMEOUT_MS + 550);
    });
    expect(button(/Decline result unconfirmed/).props.disabled).toBe(true);
    expect(callApi.hangup).toHaveBeenCalledTimes(1);
    expect(callApi.hangup).toHaveBeenCalledWith(87, "decline");
    expect(callApi.answer).not.toHaveBeenCalled();
    expect(callApi.getIncomingCallStatus).not.toHaveBeenCalled();
    await act(async () => { pending.resolve(); });
    expect(renderer!.toJSON()).toBeNull();
    expect(desktop.close).not.toHaveBeenCalled();
  });

  it("ignores a stale Decline click after the main call has connected", async () => {
    await mountInline(call);
    const decline = button("Decline").props.onClick;
    await act(async () => {
      useCallStore.getState().updateCallState(call.callId, "connected");
      decline();
    });
    expect(callApi.hangup).not.toHaveBeenCalled();
  });

  it("keeps pre-answer audio preferences and allows retry when the native decline loses the race", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.mocked(callApi.hangup).mockRejectedValueOnce(new Error("Incoming call is no longer ringing"));
    await mountInline(call);
    await act(async () => { button("Decline").props.onClick(); });
    expect(callApi.hangup).toHaveBeenCalledWith(call.callId, "decline");
    expect(localStorage.removeItem).not.toHaveBeenCalledWith("calltrix:pending-call-mute:87");
    expect(localStorage.removeItem).not.toHaveBeenCalledWith("calltrix:call-speaker-mute:87");
    expect(useCallStore.getState().callActionError).toBeNull();
    expect(button("Answer").props.disabled).toBe(false);
    await act(async () => { button("Answer").props.onClick(); });
    expect(callApi.answer).toHaveBeenCalledOnce();
  });

  it.each(["pending", "unconfirmed"] as const)("honors a %s transfer from before mount until the main window releases it", async phase => {
    const existingAction = { callId: call.callId, action: "transfer" as const, phase };
    await mountInline(call, existingAction);
    expect(button("Answer").props.disabled).toBe(true);
    expect(button("Decline").props.disabled).toBe(true);
    expect(button("Transfer call").props["aria-busy"]).toBe(phase === "pending");
    await act(async () => { button("Decline").props.onClick(); });
    expect(callApi.hangup).not.toHaveBeenCalled();
    await act(async () => {
      renderer!.update(createElement(InlineIncomingCall, { call, existingAction: { ...existingAction, callId: 18 } }));
    });
    expect(button("Decline").props.disabled).toBe(false);
    await act(async () => { button("Decline").props.onClick(); });
    expect(callApi.hangup).toHaveBeenCalledWith(call.callId, "decline");
  });

  it("transfers the selected call, retaining the target for retry on failure", async () => {
    const redirect = vi.spyOn(callApi, "redirectIncoming")
      .mockRejectedValueOnce(new Error("synthetic rejection"))
      .mockResolvedValueOnce();
    vi.spyOn(console, "error").mockImplementation(() => {});
    await mountInline(call);
    await act(async () => { button("Transfer call").props.onClick(); });
    const target = renderer!.root.findByType("input");
    expect(target.props["aria-label"]).toBe("Transfer target");
    await act(async () => { target.props.onChange({ target: { value: " 1234 " } }); });
    const submitTransfer = () => renderer!.root.findByType("form").props.onSubmit({ preventDefault: vi.fn() });
    await act(async () => { submitTransfer(); });
    expect(renderer!.root.findByProps({ role: "alert" }).children.join("")).toContain("Could not transfer");
    await act(async () => { submitTransfer(); });
    expect(redirect.mock.calls).toEqual([[{ callId: 87, targetNumber: "1234" }], [{ callId: 87, targetNumber: "1234" }]]);
    expect(renderer!.toJSON()).toBeNull();
    expect(desktop.close).not.toHaveBeenCalled();
  });
});

describe("IncomingCallWindow unconfirmed recovery", () => {
  it("bounds long caller details in the popup and keeps transfer and answer accessible", async () => {
    const remoteName = "Sample caller ".repeat(18);
    const remoteNumber = "1".repeat(64);
    vi.mocked(callApi.getIncomingCallDetails).mockResolvedValue({ ...incomingCall(), remoteName, remoteNumber });
    await mountPopup();
    expect(renderer!.root.findByProps({ title: remoteName.trim() }).props.className).toContain("line-clamp-2");
    expect(renderer!.root.findByProps({ title: remoteNumber }).props.className).toContain("truncate");
    await act(async () => { button("Transfer call").props.onClick(); });
    expect(renderer!.root.findByProps({ title: remoteName.trim() }).props.className).toContain("truncate");
    await act(async () => { button("Cancel transfer").props.onClick(); });
    expect(button("Answer").props.disabled).toBe(false);
    expect(button("Decline").props.disabled).toBe(false);
  });

  const overlappingAnswer = "Call 77 answer is already in progress";

  it.each(["connected", "disconnected", "absent"] as const)("keeps a competing answer pending until the scoped SIP state is %s", async outcome => {
    vi.mocked(callApi.answer).mockRejectedValueOnce(overlappingAnswer);
    vi.mocked(callApi.getIncomingCallStatus).mockResolvedValue({ callId: 77, direction: "incoming", state: "connecting" });
    const phases: string[] = [];
    const stop = subscribeToIncomingCallActionUpdates(update => { if (update.action === "answer") phases.push(update.phase); });
    await mountPopup();
    await act(async () => { button("Answer").props.onClick(); });
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(desktop.close).not.toHaveBeenCalled();
    expect(phases).toEqual(["pending"]);
    const blocked = button(/Answer result unconfirmed/);
    expect(blocked.props.disabled).toBe(true);
    await act(async () => { blocked.props.onClick(); });
    expect(callApi.answer).toHaveBeenCalledTimes(1);
    vi.mocked(callApi.getIncomingCallStatus).mockResolvedValue(outcome === "absent" ? null : { callId: 77, direction: "incoming", state: outcome });
    await act(async () => { await vi.advanceTimersByTimeAsync(650); });
    expect(desktop.close).toHaveBeenCalledOnce();
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);
    expect(phases).toEqual(["pending", "completed"]);
    stop();
  });

  it.each([true, false])("lets the operator retry when the winner fails (failure arrives first: %s)", async first => {
    const local = deferred<void>();
    vi.mocked(callApi.answer).mockReturnValueOnce(local.promise);
    vi.mocked(callApi.getIncomingCallStatus).mockResolvedValue({ callId: 77, direction: "incoming", state: "connecting" });
    const failed = () => publishIncomingCallActionUpdate({ callId: 77, action: "answer", phase: "failed", message: "Could not open the call audio devices." });
    await mountPopup();
    await act(async () => { button("Answer").props.onClick(); });
    if (first) await act(async () => { failed(); });
    await act(async () => { local.reject(new Error(overlappingAnswer)); });
    if (!first) await act(async () => { failed(); });
    expect(JSON.stringify(renderer!.toJSON())).toContain("Could not open the call audio devices.");
    expect(button("Answer").props.disabled).toBe(false);
    expect(desktop.close).not.toHaveBeenCalled();
    await act(async () => { button("Answer").props.onClick(); });
    expect(callApi.answer).toHaveBeenCalledTimes(2);
  });

  it("ignores a delayed duplicate rejection after the winner already completed", async () => {
    const local = deferred<void>();
    vi.mocked(callApi.answer).mockReturnValueOnce(local.promise);
    const phases: string[] = [];
    const stop = subscribeToIncomingCallActionUpdates(update => phases.push(update.phase));
    await mountPopup();
    await act(async () => { button("Answer").props.onClick(); });
    await act(async () => { publishIncomingCallActionUpdate({ callId: 77, action: "answer", phase: "completed" }); });
    await act(async () => { local.reject(new Error(overlappingAnswer)); await vi.advanceTimersByTimeAsync(200); });
    expect(phases).toEqual(["pending", "completed"]);
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);
    expect(desktop.close).toHaveBeenCalledOnce();
    stop();
  });

  it("uses a fresh return to ringing to unlock a failed answer even if the owner window disappears", async () => {
    vi.mocked(callApi.answer).mockRejectedValueOnce(overlappingAnswer);
    await mountPopup();
    await act(async () => { button("Answer").props.onClick(); });
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);
    expect(button("Answer").props.disabled).toBe(false);
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(desktop.close).not.toHaveBeenCalled();
    await act(async () => { button("Answer").props.onClick(); });
    expect(callApi.answer).toHaveBeenCalledTimes(2);
  });

  it("discards a ringing snapshot started before a late duplicate IPC result", async () => {
    const local = deferred<void>();
    const stale = deferred<IncomingCallStatus | null>();
    vi.mocked(callApi.answer).mockReturnValueOnce(local.promise);
    vi.mocked(callApi.getIncomingCallStatus).mockReturnValueOnce(stale.promise)
      .mockResolvedValue({ callId: 77, direction: "incoming", state: "connected" });
    await mountPopup();
    await act(async () => { button("Answer").props.onClick(); await vi.advanceTimersByTimeAsync(CALL_ACTION_PENDING_TIMEOUT_MS); });
    expect(callApi.getIncomingCallStatus).toHaveBeenCalledOnce();
    await act(async () => { local.reject(new Error(overlappingAnswer)); });
    await act(async () => { stale.resolve({ callId: 77, direction: "incoming", state: "ringing" }); });
    expect(button(/Answer result unconfirmed/).props.disabled).toBe(true);
    expect(desktop.close).not.toHaveBeenCalled();
    await act(async () => { await vi.advanceTimersByTimeAsync(650); });
    expect(desktop.close).toHaveBeenCalledOnce();
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);
  });

  it.each(["access", "read"])("protects the microphone when the popup is denied storage %s", async denial => {
    const denied = () => { throw new Error("storage unavailable"); };
    if (denial === "access") {
      Object.defineProperty(window, "localStorage", { get: denied, configurable: true });
      // Both the audio preference and the fallback action channel lose access.
      Object.defineProperty(globalThis, "localStorage", { get: denied, configurable: true });
    } else {
      Object.assign(window, { localStorage: { getItem: denied } });
    }
    await mountPopup();
    await act(async () => { button("Answer").props.onClick(); });
    expect(callApi.answer).toHaveBeenCalledWith(77, false, undefined, { microphoneMuted: true, speakerMuted: false });
  });

  it("marks the configured popup hotkey as the answer source", async () => {
    Object.assign(window, { localStorage });
    vi.mocked(localStorage.getItem).mockImplementation(key =>
      key === "calltrix:pending-call-mute:77" || key === "calltrix:pre-call-speaker-mute" ? "1" : null);
    await mountPopup();
    await act(async () => {
      window.dispatchEvent(Object.assign(new Event("keydown", { cancelable: true }), { key: "F3" }));
    });
    expect(vi.mocked(callApi.answer).mock.calls).toEqual([[77, false, "hotkey", { microphoneMuted: true, speakerMuted: true }]]);
  });

  it("keeps hung Answer blocked through setup states and allows retry after rejection", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const backend = deferred<void>();
    vi.mocked(callApi.answer).mockReturnValueOnce(backend.promise);
    await mountPopup();

    await act(async () => {
      button("Answer").props.onClick();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(CALL_ACTION_PENDING_TIMEOUT_MS);
    });

    const unconfirmed = button(/Answer result unconfirmed/);
    expect(unconfirmed.props.disabled).toBe(true);
    expect(unconfirmed.props["aria-busy"]).toBe(false);
    await act(async () => {
      unconfirmed.props.onClick();
    });
    expect(callApi.answer).toHaveBeenCalledTimes(1);
    expect(callApi.answer).toHaveBeenCalledWith(77, false, undefined, { microphoneMuted: false, speakerMuted: false });

    vi.mocked(callApi.getIncomingCallStatus).mockResolvedValue({
      callId: 77,
      state: "connecting",
      direction: "incoming",
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(desktop.close).not.toHaveBeenCalled();
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([77]);
    expect(button(/Answer result unconfirmed/).props.disabled).toBe(true);

    vi.mocked(callApi.getIncomingCallStatus).mockResolvedValue({
      callId: 77,
      state: "ringing",
      direction: "incoming",
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(desktop.close).not.toHaveBeenCalled();
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([77]);
    expect(callApi.getActiveCalls).not.toHaveBeenCalled();

    backend.reject(new Error("Synthetic late Answer rejection"));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);
    await act(async () => {
      button("Answer").props.onClick();
      await Promise.resolve();
    });
    expect(callApi.answer).toHaveBeenCalledTimes(2);
  });

  it("routes hung Decline through one guard until a local empty snapshot proves termination", async () => {
    const backend = deferred<void>();
    vi.mocked(callApi.hangup).mockReturnValueOnce(backend.promise);
    await mountPopup();

    await act(async () => {
      button("Decline").props.onClick();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(CALL_ACTION_PENDING_TIMEOUT_MS);
    });

    const unconfirmed = button(/Decline result unconfirmed/);
    expect(unconfirmed.props.disabled).toBe(true);
    expect(unconfirmed.props["aria-busy"]).toBe(false);
    await act(async () => {
      unconfirmed.props.onClick();
    });
    expect(callApi.hangup).toHaveBeenCalledTimes(1);
    expect(callApi.hangup).toHaveBeenCalledWith(77, "decline");

    vi.mocked(callApi.getIncomingCallStatus).mockResolvedValue(null);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(desktop.close).toHaveBeenCalledTimes(1);
    expect(useCallStore.getState().hangupUnconfirmedCallIds).toEqual([]);
    expect(callApi.getActiveCalls).not.toHaveBeenCalled();

    backend.resolve();
    await act(async () => {
      await Promise.resolve();
    });
  });
});
