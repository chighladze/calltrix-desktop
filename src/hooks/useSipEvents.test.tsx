import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isPermissionGranted, requestPermission } from "@tauri-apps/plugin-notification";
import type { ActiveCall, AppSettings } from "../types";
import activeCallFixture from "../../tests/contract/active_call.json";

const { handlers, playback, sounds, getActiveCalls, pollEvents, invoke, unminimize } = vi.hoisted(() => {
  const playback = { loop: null as "ringback" | "incoming" | "busy" | null };
  const stopAllSounds = vi.fn(() => { playback.loop = null; });
  return {
    handlers: new Map<string, (event: { payload: unknown }) => void>(),
    playback,
    sounds: {
      stopAllSounds,
      startRingback: vi.fn(() => { stopAllSounds(); playback.loop = "ringback"; }),
      startIncomingRing: vi.fn(() => { stopAllSounds(); playback.loop = "incoming"; }),
      startBusyTone: vi.fn(() => { stopAllSounds(); playback.loop = "busy"; }),
      stopRingback: vi.fn(() => { if (playback.loop === "ringback") playback.loop = null; }),
      stopIncomingRing: vi.fn(() => { if (playback.loop === "incoming") playback.loop = null; }),
      stopBusyTone: vi.fn(() => { if (playback.loop === "busy") playback.loop = null; }),
      playConnectBeep: vi.fn(),
      playDisconnectBeep: vi.fn(),
    },
    getActiveCalls: vi.fn(),
    pollEvents: vi.fn(),
    invoke: vi.fn(),
    unminimize: vi.fn(async () => {}),
  };
});

vi.mock("../utils/callSounds", () => sounds);
vi.mock("../utils/api", async (importOriginal) => ({
  ...await importOriginal<typeof import("../utils/api")>(),
  accountApi: { getAll: vi.fn(async () => []) },
  callApi: { getActiveCalls, pollEvents },
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({
    unminimize,
    listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
      handlers.set(name, handler);
      return () => handlers.delete(name);
    },
  }),
}));
vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: vi.fn(async () => false),
  requestPermission: vi.fn(async () => "denied"),
  sendNotification: vi.fn(),
}));
vi.mock("../utils/callPopupLifecycle", () => ({
  closeIncomingCallPopupReliably: vi.fn(async () => true),
  getOpenIncomingCallPopups: vi.fn(async () => new Map()),
}));
vi.mock("../utils/popupWindowPosition", () => ({
  createPositionedPopup: vi.fn(async () => ({ close: vi.fn() })),
  recheckIncomingPopupPosition: vi.fn(),
  persistPopupPositionOnMove: vi.fn(),
  stopTrackingPopupMoves: vi.fn(),
  INCOMING_CALL_POPUP_POSITION_KEYS: { x: "x", y: "y" },
}));
vi.mock("../utils/incomingCallActionChannel", () => ({
  publishIncomingCallActionUpdate: vi.fn(),
  subscribeToIncomingCallActionUpdates: vi.fn(() => () => {}),
}));

import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import { useCallStore } from "../store/callStore";
import { useSipEvents } from "./useSipEvents";
import { publishIncomingCallActionUpdate, subscribeToIncomingCallActionUpdates } from "../utils/incomingCallActionChannel";
import { createPositionedPopup, recheckIncomingPopupPosition } from "../utils/popupWindowPosition";
import { closeIncomingCallPopupReliably, getOpenIncomingCallPopups } from "../utils/callPopupLifecycle";
import { appNotificationReducer, createAppNotificationState } from "../utils/appNotifications";

function call(callId: number, state: ActiveCall["state"], direction: ActiveCall["direction"] = "outgoing"): ActiveCall {
  return { ...activeCallFixture, id: `${callId}`, callId, state, direction, isRecording: false,
    isEncrypted: false, mediaSecurity: undefined, connectedAt: null };
}
let renderer: ReactTestRenderer | undefined;
function Harness() {
  const inlineCalls = useSipEvents();
  return <>{inlineCalls.map(call => <span key={call.callId} data-call-id={call.callId} />)}</>;
}
function inlineCallIds() {
  return renderer!.root.findAllByType("span").map(node => node.props["data-call-id"]);
}
function popup(callId: number) {
  return { label: `incoming-call-${callId}`, close: vi.fn(async () => {}), onMoved: vi.fn() };
}
function deliverAction(update: Parameters<typeof publishIncomingCallActionUpdate>[0], via: "local" | "channel" = "channel") {
  const listeners = vi.mocked(subscribeToIncomingCallActionUpdates).mock.calls;
  act(() => listeners[listeners.length - 1][0](update, via));
}
async function mount(calls: ActiveCall[]) {
  useCallStore.setState({ activeCalls: calls });
  await act(async () => { renderer = create(<Harness />); });
}
async function emit(name: string, payload: unknown) {
  expect(handlers.has(name)).toBe(true);
  await act(async () => { handlers.get(name)!({ payload }); });
}
beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  vi.mocked(publishIncomingCallActionUpdate).mockReset();
  vi.mocked(recheckIncomingPopupPosition).mockReset().mockResolvedValue({ x: 410, y: 90 });
  handlers.clear();
  playback.loop = null;
  useAccountStore.setState(useAccountStore.getInitialState());
  useCallStore.setState(useCallStore.getInitialState());
  useAppStore.setState(useAppStore.getInitialState());
  pollEvents.mockResolvedValue([]);
  getActiveCalls.mockImplementation(async () => useCallStore.getState().activeCalls);
  vi.mocked(getOpenIncomingCallPopups).mockImplementation(async () => new Map());
});
afterEach(() => {
  act(() => renderer?.unmount());
  renderer = undefined;
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it("uses confirmed poll and push security only for the matching established call", async () => {
  pollEvents.mockResolvedValueOnce([
    { callId: 1531, state: "connected", mediaSecurity: "tlsSrtp" },
    { callId: 1532, state: "early", mediaSecurity: "tlsSrtp" },
  ]);
  await mount([call(1531, "dialing"), call(1532, "dialing")]);
  const first = () => useCallStore.getState().activeCalls[0];
  const second = () => useCallStore.getState().activeCalls[1];
  expect(first()).toMatchObject({ mediaSecurity: "tlsSrtp", isEncrypted: true });
  expect(second().mediaSecurity).toBeUndefined();
  await emit("sip-call-state", { callId: 1532, state: "connected", mediaSecurity: "unknown" });
  expect(second().mediaSecurity).toBeUndefined();
  await emit("sip-call-state", { callId: 1532, state: "connected", mediaSecurity: "tlsRtp" });
  expect(second()).toMatchObject({ mediaSecurity: "tlsRtp", isEncrypted: false });
  await emit("sip-call-state", { callId: 1532, state: "connected", mediaSecurity: "tcpRtp" });
  expect(second()).toMatchObject({ mediaSecurity: "tcpRtp", isEncrypted: false });
  await emit("sip-call-state", { callId: 1531, state: "onHold" });
  expect(first()).toMatchObject({ mediaSecurity: "tlsSrtp", isEncrypted: true });
});

it("maps only the expected polled outgoing disconnect to secure audio guidance", async () => {
  const failure = { callId: 1533, state: "disconnected", mediaError: "secureAudioNegotiationFailed" };
  pollEvents.mockResolvedValueOnce([failure]);
  await mount([call(1533, "dialing")]);
  expect(useCallStore.getState().callActionError).toContain("mandatory SDES-SRTP and G.711");
  expect(sounds.startBusyTone).not.toHaveBeenCalled();
  useCallStore.getState().setCallActionError(null);
  await emit("sip-call-state", failure);
  expect(useCallStore.getState().callActionError).toBeNull();
});

it("ignores unrelated media failures and unknown server error text", async () => {
  await mount([call(1534, "ringing", "incoming"), call(1535, "dialing")]);
  const failure = { state: "disconnected", mediaError: "secureAudioNegotiationFailed" };
  await emit("sip-call-state", { ...failure, callId: 1534 });
  await emit("sip-call-state", { ...failure, callId: 1536 });
  await emit("sip-call-state", { ...failure, callId: 1535, state: "early" });
  await emit("sip-call-state", { ...failure, callId: 1535, mediaError: "private.example.invalid" });
  expect(useCallStore.getState().callActionError).toBeNull();
});

it("passes the reason for an unconfirmed disconnect from the SIP event to the account store", async () => {
  await mount([]);
  await emit("sip-reg-status", {
    accountId: "test-account", status: "unregisterFailed", message: "Unregister was not confirmed before timeout",
  });
  const accounts = useAccountStore.getState();
  expect(accounts.getStatus("test-account")).toBe("unregisterFailed");
  expect(accounts.unregisterFailureMessages.get("test-account")).toContain("Timed out");
});

describe("SIP desktop notifications", () => {
  it("contains a native notification failure while the incoming call stays available", async () => {
    vi.mocked(isPermissionGranted).mockResolvedValueOnce(true);
    invoke.mockRejectedValueOnce("synthetic private failure");
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    await mount([]);
    await emit("sip-incoming-call", {
      callId: 1001, remoteUri: "sip:1002@example.test", remoteName: "Synthetic", remoteNumber: "1002",
    });

    expect(invoke).toHaveBeenCalledWith("plugin:notification|notify", {
      options: { title: "Incoming call", body: "Open Calltrix to view caller details" },
    });
    expect(warn.mock.calls).toContainEqual(["[SIP] Desktop notification unavailable."]);
    expect(warn.mock.calls.flat()).not.toContain("synthetic private failure");
    expect(useCallStore.getState().activeCalls).toEqual([expect.objectContaining({ callId: 1001, state: "ringing" })]);
    expect(playback.loop).toBe("incoming");
    expect(createPositionedPopup).toHaveBeenCalledOnce();
  });

  it.each([false, true])("checks the notification preference and permission when enabled=%s", async (enabled) => {
    useAppStore.setState({ settings: { enableNotifications: enabled } as AppSettings });
    await mount([]);
    await emit("sip-incoming-message", { remoteNumber: "1002", content: "Synthetic" });

    expect(isPermissionGranted).toHaveBeenCalledTimes(enabled ? 1 : 0);
    expect(requestPermission).toHaveBeenCalledTimes(enabled ? 1 : 0);
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("SIP event sound ownership", () => {
  it.each(["connected", "onHold", "disconnected"] as const)(
    "keeps another outgoing call audible when one call becomes %s, including the next snapshot",
    async state => {
      await mount([call(101, "ringing"), call(102, "early")]);
      expect(playback.loop).toBe("ringback");

      await emit("sip-call-state", { callId: 101, state });
      expect(playback.loop).toBe("ringback");
      await act(async () => { await vi.advanceTimersByTimeAsync(500); });
      expect(getActiveCalls).toHaveBeenCalledTimes(2);
      expect(playback.loop).toBe("ringback");
      expect(sounds.startRingback).toHaveBeenCalledOnce();
    },
  );

  it("preserves incoming ringing across another call's RTP event and resumes waiting outgoing ringback", async () => {
    await mount([call(201, "early"), call(202, "early")]);
    await emit("sip-incoming-call", {
      callId: 203, remoteUri: "sip:1001@example.test", remoteName: "Synthetic", remoteNumber: "1001",
    });
    expect(playback.loop).toBe("incoming");

    await emit("sip-remote-media-started", { callId: 201 });
    expect(playback.loop).toBe("incoming");
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(playback.loop).toBe("incoming");

    await emit("sip-call-state", { callId: 203, state: "disconnected" });
    expect(playback.loop).toBe("ringback");
    await emit("sip-remote-media-started", { callId: 202 });
    expect(playback.loop).toBeNull();
  });

  it("keeps another incoming call ringing when the first connects", async () => {
    await mount([call(301, "ringing", "incoming"), call(302, "ringing", "incoming")]);
    expect(playback.loop).toBe("incoming");
    await emit("sip-call-state", { callId: 301, state: "connected" });
    expect(playback.loop).toBe("incoming");
    await emit("sip-call-state", { callId: 302, state: "connected" });
    expect(playback.loop).toBeNull();
  });

  it("does not let a previous busy-tone timer stop a newer outgoing call", async () => {
    await mount([call(401, "early")]);
    getActiveCalls.mockRejectedValue(new Error("Snapshot unavailable"));
    await emit("sip-call-state", { callId: 401, state: "disconnected" });
    expect(playback.loop).toBe("busy");
    act(() => useCallStore.getState().addActiveCall(call(402, "ringing")));
    expect(playback.loop).toBe("ringback");
    await act(async () => { await vi.advanceTimersByTimeAsync(2200); });
    expect(playback.loop).toBe("ringback");
  });

  it("stops on disabled sounds and restores the correct owner when enabled", async () => {
    await mount([call(501, "early"), call(502, "ringing", "incoming")]);
    act(() => useAppStore.setState({ settings: { enableSounds: false } as AppSettings }));
    expect(playback.loop).toBeNull();
    await emit("sip-remote-media-started", { callId: 501 });
    act(() => useAppStore.setState({ settings: null }));
    expect(playback.loop).toBe("incoming");
    await emit("sip-call-state", { callId: 502, state: "connected" });
    expect(playback.loop).toBeNull();
  });

  it.each(["disconnect", "snapshot removal"])("completes failed transfer feedback on %s before the next answer", async terminal => {
    let notifications = appNotificationReducer(createAppNotificationState(), {
      type: "incoming", update: { callId: 601, action: "transfer", phase: "failed", message: "Could not transfer incoming call." },
    });
    vi.mocked(publishIncomingCallActionUpdate).mockImplementation(update => {
      notifications = appNotificationReducer(notifications, { type: "incoming", update });
    });
    await mount([call(601, "ringing", "incoming")]);
    publishIncomingCallActionUpdate({ callId: 601, action: "decline", phase: "pending" });
    if (terminal === "disconnect") {
      await emit("sip-call-state", { callId: 601, state: "disconnected" });
    } else {
      getActiveCalls.mockResolvedValueOnce([]);
      await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    }
    expect(notifications.items).toEqual([]);
    expect(publishIncomingCallActionUpdate).toHaveBeenCalledWith({ callId: 601, action: "transfer", phase: "completed" });
    publishIncomingCallActionUpdate({ callId: 602, action: "answer", phase: "pending" });
    expect(notifications.items).toHaveLength(1);
    expect(notifications.items[0]).toMatchObject({ tone: "pending", title: "Answering incoming call…" });
  });

  it("does not complete transfer feedback merely because the call connects", async () => {
    await mount([call(701, "ringing", "incoming")]);
    await emit("sip-call-state", { callId: 701, state: "connected" });
    expect(publishIncomingCallActionUpdate).not.toHaveBeenCalledWith({ callId: 701, action: "transfer", phase: "completed" });
    await emit("sip-call-state", { callId: 701, state: "disconnected" });
    expect(publishIncomingCallActionUpdate).toHaveBeenCalledWith({ callId: 701, action: "transfer", phase: "completed" });
  });

  it("verifies the original window before replacing it when several WebView lists are incomplete", async () => {
    const callId = 1381;
    await mount([call(callId, "ringing", "incoming")]);
    const options = vi.mocked(createPositionedPopup).mock.calls[0][0];
    options.onReady?.();
    const original = await vi.mocked(createPositionedPopup).mock.results[0].value;
    await act(async () => { await vi.advanceTimersByTimeAsync(4000); });
    expect(recheckIncomingPopupPosition).toHaveBeenCalledWith(original);
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map([[callId, popup(callId)]]));
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
    expect(createPositionedPopup).toHaveBeenCalledOnce();
    expect(closeIncomingCallPopupReliably).not.toHaveBeenCalled();
    expect(inlineCallIds()).toEqual([]);
    expect(options.windowOptions.preventOverflow).toBe(true);
    await emit("sip-call-state", { callId, state: "disconnected" });
    expect(closeIncomingCallPopupReliably).toHaveBeenCalledOnce();
  });

  it("keeps a visible ringing window through a burst of invalid display layouts", async () => {
    const callId = 1382;
    const existing = popup(callId);
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map([[callId, existing]]));
    await mount([call(callId, "ringing", "incoming")]);
    vi.mocked(recheckIncomingPopupPosition).mockResolvedValue(null);
    for (let n = 0; n < 6; n++) {
      await emit("tauri://resize", {});
      await act(async () => { await vi.advanceTimersByTimeAsync(120); });
    }
    vi.mocked(recheckIncomingPopupPosition).mockResolvedValue({ x: 30, y: 10 });
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(inlineCallIds()).toEqual([]);
    expect(closeIncomingCallPopupReliably).not.toHaveBeenCalled();
    expect(createPositionedPopup).not.toHaveBeenCalled();
  });

  it("recovers a destroyed window even when enumeration fails and ignores unrelated placement errors", async () => {
    const callId = 1383;
    await mount([call(callId, "ringing", "incoming")]);
    vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.();
    vi.mocked(getOpenIncomingCallPopups).mockRejectedValue(new Error("Enumeration failed"));
    vi.mocked(recheckIncomingPopupPosition).mockRejectedValue("Unable to read call window size");
    await act(async () => { await vi.advanceTimersByTimeAsync(2500); });
    expect(createPositionedPopup).toHaveBeenCalledOnce();
    vi.mocked(recheckIncomingPopupPosition).mockRejectedValue("Call window is unavailable");
    await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
    expect(createPositionedPopup).toHaveBeenCalledTimes(2);
    expect(inlineCallIds()).toEqual([]);
  });

  it("does not fail an ongoing transfer when the list omits its live owner", async () => {
    const callId = 1384;
    await mount([call(callId, "ringing", "incoming")]);
    vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.();
    deliverAction({ callId, action: "transfer", phase: "pending" });
    await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map([[callId, popup(callId)]]));
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(publishIncomingCallActionUpdate).not.toHaveBeenCalled();
    expect(closeIncomingCallPopupReliably).not.toHaveBeenCalled();
    expect(inlineCallIds()).toEqual([]);
    expect(createPositionedPopup).toHaveBeenCalledOnce();
  });

  it("preserves the pending transfer when Windows cannot read the popup handle", async () => {
    const callId = 1386;
    await mount([call(callId, "ringing", "incoming")]);
    vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.();
    vi.mocked(recheckIncomingPopupPosition).mockRejectedValue("Unable to read call window handle");
    deliverAction({ callId, action: "transfer", phase: "pending" });
    await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
    expect(recheckIncomingPopupPosition).toHaveBeenCalled();
    expect(publishIncomingCallActionUpdate).not.toHaveBeenCalled();
    expect(closeIncomingCallPopupReliably).not.toHaveBeenCalled();
    expect(inlineCallIds()).toEqual([]);
    expect(createPositionedPopup).toHaveBeenCalledOnce();
  });

  it("discards an old window lookup when the transfer finishes before its result", async () => {
    const callId = 1385;
    await mount([call(callId, "ringing", "incoming")]);
    vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.();
    let reject!: (reason: string) => void;
    vi.mocked(recheckIncomingPopupPosition).mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
    deliverAction({ callId, action: "transfer", phase: "pending" });
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    deliverAction({ callId, action: "transfer", phase: "completed" });
    await act(async () => { reject("Call window is unavailable"); });
    expect(publishIncomingCallActionUpdate).not.toHaveBeenCalled();
    expect(inlineCallIds()).toEqual([]);
  });

  it("reopens a ringing call popup only after two native checks lose its tracked WebView", async () => {
    await mount([]);
    await emit("sip-incoming-call", {
      callId: 801, remoteUri: "sip:1001@example.test", remoteName: "Synthetic", remoteNumber: "1001",
    });
    expect(createPositionedPopup).toHaveBeenCalledTimes(1);
    vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.();

    // The native window was destroyed without a terminal SIP event. Its JS
    // handle remains in incomingPopups until reconciliation observes absence.
    // Idle startup schedules its first authoritative snapshot after 5 seconds.
    vi.mocked(recheckIncomingPopupPosition).mockRejectedValue("Call window is unavailable");
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(useCallStore.getState().activeCalls.find(item => item.callId === 801)?.state).toBe("ringing");
    expect(createPositionedPopup).toHaveBeenCalledOnce();
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(createPositionedPopup).toHaveBeenCalledOnce();
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(createPositionedPopup).toHaveBeenCalledTimes(2);

    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(createPositionedPopup).toHaveBeenCalledTimes(2);
    await emit("sip-call-state", { callId: 801, state: "disconnected" });
  });

  it("keeps a no-space call inline through recovery and clears it on connection", async () => {
    await mount([]);
    await emit("sip-incoming-call", { callId: 1301, remoteNumber: "1001" });
    const { onInline } = vi.mocked(createPositionedPopup).mock.calls[0][0];
    act(() => onInline());
    expect(inlineCallIds()).toEqual([1301]);
    await emit("sip-incoming-call", { callId: 1301, remoteNumber: "1001" });
    await act(async () => { await vi.advanceTimersByTimeAsync(5500); });
    expect(createPositionedPopup).toHaveBeenCalledOnce();

    await emit("sip-incoming-call", { callId: 1302, remoteNumber: "1002" });
    act(() => vi.mocked(createPositionedPopup).mock.calls[1][0].onInline());
    await emit("sip-call-state", { callId: 1301, state: "connecting" });
    expect(inlineCallIds()).toEqual([1301, 1302]);
    await emit("sip-call-state", { callId: 1301, state: "connected" });
    expect(inlineCallIds()).toEqual([1302]);
    await emit("sip-call-state", { callId: 1302, state: "disconnected" });
    expect(inlineCallIds()).toEqual([]);
    act(() => onInline());
    expect(inlineCallIds()).toEqual([]);
  });

  it.each([true, false])("respects bring-to-front after the last native creation failure (%s)", async enabled => {
    const callId = enabled ? 1311 : 1312;
    useAppStore.setState({ settings: { bringToFrontOnIncoming: enabled } as AppSettings });
    await mount([]);
    await emit("sip-incoming-call", { callId, remoteNumber: "1001" });
    act(() => vi.mocked(createPositionedPopup).mock.calls[0][0].onError?.());
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    act(() => vi.mocked(createPositionedPopup).mock.calls[1][0].onError?.());
    expect(inlineCallIds()).toEqual([callId]);
    expect(unminimize).toHaveBeenCalledTimes(enabled ? 1 : 0);
    await act(async () => { await vi.advanceTimersByTimeAsync(5500); });
    expect(createPositionedPopup).toHaveBeenCalledTimes(2);
    await emit("sip-call-state", { callId, state: "disconnected" });
  });

  it("opens one separate topmost window after a transient discovery failure and a missed push", async () => {
    getActiveCalls.mockResolvedValue([call(1340, "ringing", "incoming")]);
    vi.mocked(getOpenIncomingCallPopups).mockRejectedValueOnce(new Error("transient"));
    await mount([]);
    await emit("sip-incoming-call", { callId: 1340 });
    expect(inlineCallIds()).toEqual([]);
    expect(createPositionedPopup).toHaveBeenCalledOnce();
    expect(vi.mocked(createPositionedPopup).mock.calls[0][0]).toMatchObject({
      label: "incoming-call-1340", bringMainToFront: true,
      windowOptions: { alwaysOnTop: true, minimizable: false, url: "/#/incoming-call?callId=1340" },
    });
  });

  it("presents a missed incoming event inline when enumeration keeps failing, without duplicating the call on recovery", async () => {
    const ringing = call(1341, "ringing", "incoming");
    getActiveCalls.mockResolvedValue([ringing]);
    vi.mocked(getOpenIncomingCallPopups).mockRejectedValueOnce(new Error("unavailable"))
      .mockRejectedValueOnce(new Error("unavailable"));
    await mount([]);
    expect(inlineCallIds()).toEqual([1341]);
    await emit("sip-incoming-call", { callId: 1341 });
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(inlineCallIds()).toEqual([1341]);
    expect(createPositionedPopup).not.toHaveBeenCalled();
    expect(unminimize).toHaveBeenCalledOnce();
  });

  it("retains one ringing popup beyond the first idle poll and repairs it without a focus event", async () => {
    const callId = 1380;
    await mount([]);
    await emit("sip-incoming-call", { callId });
    vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.();
    const windows = vi.mocked(getOpenIncomingCallPopups);
    windows.mockResolvedValueOnce(new Map()).mockResolvedValue(new Map([[callId, popup(callId)]]));
    vi.mocked(recheckIncomingPopupPosition).mockResolvedValueOnce(null);
    await act(async () => { await vi.advanceTimersByTimeAsync(12_000); });
    expect(vi.mocked(recheckIncomingPopupPosition).mock.calls.length).toBeGreaterThan(2);
    expect(createPositionedPopup).toHaveBeenCalledOnce();
    expect(closeIncomingCallPopupReliably).not.toHaveBeenCalled();
    expect(inlineCallIds()).toEqual([]);
    expect(unminimize).not.toHaveBeenCalled();
    windows.mockResolvedValue(new Map());
    await emit("sip-call-state", { callId, state: "disconnected" });
    expect(closeIncomingCallPopupReliably).toHaveBeenCalledOnce();
    const attempts = vi.mocked(recheckIncomingPopupPosition).mock.calls.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
    expect(recheckIncomingPopupPosition).toHaveBeenCalledTimes(attempts);
    expect(createPositionedPopup).toHaveBeenCalledOnce();
  });

  it("adopts a surviving popup on reload and rechecks the same window on resize", async () => {
    const existing = popup(1342);
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map([[1342, existing]]));
    await mount([call(1342, "ringing", "incoming")]);
    await act(async () => { await vi.advanceTimersByTimeAsync(600); });
    expect(recheckIncomingPopupPosition).toHaveBeenCalledWith(existing);
    expect(createPositionedPopup).not.toHaveBeenCalled();
    vi.mocked(recheckIncomingPopupPosition).mockResolvedValue(null);
    await emit("tauri://resize", {});
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(inlineCallIds()).toEqual([]);
    expect(closeIncomingCallPopupReliably).not.toHaveBeenCalled();
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(inlineCallIds()).toEqual([]);
    await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
    expect(inlineCallIds()).toEqual([1342]);
    expect(closeIncomingCallPopupReliably).toHaveBeenCalledWith(1342, existing);
  });

  it("keeps the action owner alive when a resize races Answer and retries layout after rollback", async () => {
    const ringing = call(1343, "ringing", "incoming");
    await mount([ringing]);
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map([[1343, popup(1343)]]));
    vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.();
    let finish!: (value: null) => void;
    vi.mocked(recheckIncomingPopupPosition).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }))
      .mockResolvedValue(null);
    await emit("tauri://resize", {});
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    deliverAction({ callId: 1343, action: "answer", phase: "pending" });
    await emit("sip-call-state", { callId: 1343, state: "connecting" });
    await act(async () => { finish(null); });
    expect(inlineCallIds()).toEqual([]);
    expect(closeIncomingCallPopupReliably).not.toHaveBeenCalled();
    // An out-of-order Ringing event alone must not undo Connecting.
    await emit("sip-call-state", { callId: 1343, state: "ringing" });
    expect(useCallStore.getState().activeCalls[0].state).toBe("connecting");
    getActiveCalls.mockResolvedValue([ringing]);
    await act(async () => { await vi.advanceTimersByTimeAsync(550); });
    expect(useCallStore.getState().activeCalls[0].state).toBe("ringing");
    expect(closeIncomingCallPopupReliably).not.toHaveBeenCalled();
    deliverAction({ callId: 1343, action: "answer", phase: "failed", message: "Retry" });
    await act(async () => { await vi.advanceTimersByTimeAsync(150); });
    expect(inlineCallIds()).toEqual([]);
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
    expect(inlineCallIds()).toEqual([1343]);
    expect(closeIncomingCallPopupReliably).toHaveBeenCalledOnce();
  });

  it.each([false, true])("recovers a lost popup's Answer after a fresh rollback (late pending: %s)", async late => {
    const callId = late ? 1345 : 1344;
    await mount([call(callId, "ringing", "incoming")]);
    vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.();
    if (late) {
      vi.mocked(recheckIncomingPopupPosition).mockResolvedValue(null);
      await emit("tauri://resize", {});
      await act(async () => { await vi.advanceTimersByTimeAsync(100); });
      expect(inlineCallIds()).toEqual([]);
      await emit("tauri://resize", {});
      await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
      expect(inlineCallIds()).toEqual([callId]);
    }
    vi.mocked(recheckIncomingPopupPosition).mockRejectedValue("Call window is unavailable");
    if (late) invoke.mockRejectedValueOnce("Call window is unavailable");
    deliverAction({ callId, action: "answer", phase: "pending" });
    await emit("sip-call-state", { callId, state: "connecting" });
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(publishIncomingCallActionUpdate).not.toHaveBeenCalled();
    getActiveCalls.mockResolvedValue([call(callId, "ringing", "incoming")]);
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(publishIncomingCallActionUpdate).toHaveBeenCalledWith(expect.objectContaining({
      callId, action: "answer", phase: "failed",
    }));
    expect(inlineCallIds()).toEqual([callId]);
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(publishIncomingCallActionUpdate).toHaveBeenCalledOnce();
    expect(createPositionedPopup).toHaveBeenCalledOnce();
  });

  it.each(["answer", "decline", "transfer"] as const)("recovers an abandoned popup %s even if no setup event arrived", async action => {
    const callId = 1350 + ["answer", "decline", "transfer"].indexOf(action);
    vi.mocked(recheckIncomingPopupPosition).mockRejectedValue("Call window is unavailable");
    await mount([call(callId, "ringing", "incoming")]);
    vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.();
    deliverAction({ callId, action, phase: "pending" });
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(publishIncomingCallActionUpdate).not.toHaveBeenCalled();
    expect(createPositionedPopup).toHaveBeenCalledOnce();
    // Rediscovery invalidates the earlier observation that the owner vanished.
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValueOnce(new Map([[callId, popup(callId)]]));
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(publishIncomingCallActionUpdate).not.toHaveBeenCalled();
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(publishIncomingCallActionUpdate).toHaveBeenCalledWith(expect.objectContaining({
      callId, action, phase: "failed",
    }));
    expect(inlineCallIds()).toEqual([callId]);
    expect(createPositionedPopup).toHaveBeenCalledOnce();
  });

  it("recovers a popup Answer that arrived before the first call list after reload", async () => {
    const callId = 1370;
    invoke.mockRejectedValueOnce("Call window is unavailable");
    let finish!: (calls: ActiveCall[]) => void;
    getActiveCalls.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    await mount([]);
    deliverAction({ callId, action: "answer", phase: "pending" });
    await act(async () => { finish([call(callId, "ringing", "incoming")]); });
    expect(createPositionedPopup).not.toHaveBeenCalled();
    expect(publishIncomingCallActionUpdate).not.toHaveBeenCalled();
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(inlineCallIds()).toEqual([callId]);
    expect(publishIncomingCallActionUpdate).toHaveBeenCalledWith(expect.objectContaining({
      callId, action: "answer", phase: "failed",
    }));
  });

  it("clears orphaned progress when the first call list confirms the call has ended", async () => {
    let finish!: (calls: ActiveCall[]) => void;
    getActiveCalls.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    await mount([]);
    deliverAction({ callId: 1371, action: "answer", phase: "pending" });
    await act(async () => { finish([]); });
    expect(publishIncomingCallActionUpdate).toHaveBeenCalledWith({
      callId: 1371, action: "answer", phase: "completed",
    });
    expect(createPositionedPopup).not.toHaveBeenCalled();
    expect(inlineCallIds()).toEqual([]);
  });

  it.each(["answer", "decline", "transfer"] as const)("keeps the local %s protected through its channel echo and repeated ringing snapshots", async action => {
    const callId = 1354 + ["answer", "decline", "transfer"].indexOf(action);
    await mount([call(callId, "ringing", "incoming")]);
    act(() => vi.mocked(createPositionedPopup).mock.calls[0][0].onInline());
    const update = { callId, action, phase: "pending" as const };
    deliverAction(update, "local");
    deliverAction(update);
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
    expect(publishIncomingCallActionUpdate).not.toHaveBeenCalled();
    expect(inlineCallIds()).toEqual([callId]);
  });

  it("clears lingering answer and decline feedback when only a snapshot establishes the call", async () => {
    const callId = 1346;
    await mount([call(callId, "ringing", "incoming")]);
    let notifications = createAppNotificationState();
    for (const action of ["answer", "decline"] as const) {
      const update = { callId, action, phase: "pending" as const };
      notifications = appNotificationReducer(notifications, { type: "incoming", update });
      deliverAction(update);
    }
    vi.mocked(publishIncomingCallActionUpdate).mockImplementation(update => {
      notifications = appNotificationReducer(notifications, { type: "incoming", update });
    });
    getActiveCalls.mockResolvedValue([call(callId, "connected", "incoming")]);
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(notifications.items).toEqual([]);
    expect(publishIncomingCallActionUpdate).toHaveBeenCalledTimes(2);
    expect(closeIncomingCallPopupReliably).toHaveBeenCalledOnce();
    expect(inlineCallIds()).toEqual([]);
  });

  it("rechecks a ready card when the main window is restored or maximized while ringing", async () => {
    await mount([]);
    await emit("sip-incoming-call", { callId: 1321, remoteNumber: "1001" });
    await emit("tauri://move", {});
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(recheckIncomingPopupPosition).not.toHaveBeenCalled();
    act(() => vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.());
    vi.mocked(recheckIncomingPopupPosition).mockResolvedValueOnce({ x: 420, y: 90 });
    await emit("tauri://focus", {});
    await emit("tauri://resize", {});
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(recheckIncomingPopupPosition).toHaveBeenCalledOnce();
    expect(inlineCallIds()).toEqual([]);

    vi.mocked(recheckIncomingPopupPosition).mockResolvedValue(null);
    await emit("tauri://resize", {});
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(inlineCallIds()).toEqual([]);
    await emit("tauri://resize", {});
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(inlineCallIds()).toEqual([]);
    await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
    await emit("tauri://resize", {});
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(inlineCallIds()).toEqual([1321]);
    expect(closeIncomingCallPopupReliably).toHaveBeenCalledWith(1321, expect.anything());
    await emit("tauri://focus", {});
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(recheckIncomingPopupPosition).toHaveBeenCalledTimes(4);
    await emit("sip-call-state", { callId: 1321, state: "disconnected" });
  });

  it("waits for a delayed native popup handshake before treating absence as a crash", async () => {
    await mount([call(901, "early")]);
    await emit("sip-incoming-call", {
      callId: 902, remoteUri: "sip:1002@example.test", remoteName: "Synthetic", remoteNumber: "1002",
    });
    expect(createPositionedPopup).toHaveBeenCalledTimes(1);

    // createPositionedPopup returns its handle before tauri://created and
    // call-popup-ui-ready. Native enumeration can still be empty at 500 ms.
    await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
    expect(getOpenIncomingCallPopups).toHaveBeenCalled();
    expect(createPositionedPopup).toHaveBeenCalledTimes(1);

    vi.mocked(createPositionedPopup).mock.calls[0][0].onReady?.();
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map([[902, popup(902)]]));
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(createPositionedPopup).toHaveBeenCalledTimes(1);

    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map());
    vi.mocked(recheckIncomingPopupPosition).mockRejectedValue("Call window is unavailable");
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(createPositionedPopup).toHaveBeenCalledOnce();
    await act(async () => { await vi.advanceTimersByTimeAsync(600); });
    expect(createPositionedPopup).toHaveBeenCalledTimes(2);
    await emit("sip-call-state", { callId: 902, state: "disconnected" });
  });

  it("keeps the incoming popup during answer setup and closes it once the answer completes", async () => {
    await mount([]);
    await emit("sip-incoming-call", {
      callId: 965, remoteUri: "sip:1002@example.test", remoteName: "Synthetic", remoteNumber: "1002",
    });
    const { shouldPresent } = vi.mocked(createPositionedPopup).mock.calls[0][0];
    expect(shouldPresent?.(false)).toBe(true);
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map([[965, popup(965)]]));
    await emit("sip-call-state", { callId: 965, state: "connecting" });
    expect(shouldPresent?.(false)).toBe(false);
    expect(shouldPresent?.(true)).toBe(true);
    await act(async () => { await vi.advanceTimersByTimeAsync(600); });
    expect(closeIncomingCallPopupReliably).not.toHaveBeenCalled();
    await emit("sip-call-state", { callId: 965, state: "connected" });
    expect(shouldPresent?.(true)).toBe(false);
    expect(closeIncomingCallPopupReliably).toHaveBeenCalled();
  });

  it.each(["onReady", "onError"] as const)("ignores a late %s from the renderer before recovery", async callback => {
    const callId = callback === "onReady" ? 1361 : 1362;
    const ringing = call(callId, "ringing", "incoming");
    await mount([ringing]);
    const old = vi.mocked(createPositionedPopup).mock.calls[0][0];
    act(() => renderer?.unmount());
    const surviving = popup(callId);
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map([[callId, surviving]]));
    await mount([ringing]);
    act(() => old[callback]?.());
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(closeIncomingCallPopupReliably).not.toHaveBeenCalled();
    expect(recheckIncomingPopupPosition).toHaveBeenCalledWith(surviving);
    expect(createPositionedPopup).toHaveBeenCalledOnce();
  });

  it("uses a pre-ready destruction error to schedule exactly one retry", async () => {
    await mount([call(903, "early")]);
    await emit("sip-incoming-call", {
      callId: 904, remoteUri: "sip:1004@example.test", remoteName: "Synthetic", remoteNumber: "1004",
    });
    expect(createPositionedPopup).toHaveBeenCalledOnce();
    const firstAttempt = vi.mocked(createPositionedPopup).mock.calls[0][0];
    firstAttempt.onError?.();

    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(createPositionedPopup).toHaveBeenCalledOnce();
    await act(async () => { await vi.advanceTimersByTimeAsync(50); });
    expect(createPositionedPopup).toHaveBeenCalledTimes(2);
    firstAttempt.onError?.();
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(createPositionedPopup).toHaveBeenCalledTimes(2);
    await emit("sip-call-state", { callId: 904, state: "disconnected" });
  });
});
