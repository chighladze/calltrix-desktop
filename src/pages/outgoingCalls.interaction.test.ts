import { createElement, Fragment, useState } from "react";
import { act, create, type ReactTestInstance, type ReactTestRenderer } from "react-test-renderer";
import { MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { OutgoingCallStatus } from "../components/OutgoingCallStatus";
import { useAnswerHotkey } from "../hooks/useAnswerHotkey";
import { useIncomingCallActionUpdates } from "../hooks/useIncomingCallActionUpdates";
import { useSipEvents } from "../hooks/useSipEvents";
import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import { useCallStore } from "../store/callStore";
import type { Account, ActiveCall, AppSettings, CallRecord, Contact } from "../types";
import { accountApi, callApi, contactApi, settingsApi } from "../utils/api";
import {
  CALL_ACTION_PENDING_TIMEOUT_MS,
  OUTGOING_SETUP_TIMEOUT_MS,
} from "../utils/outgoingCall";
import {
  getCallSpeakerMute,
  getPendingCallMute,
  getPreCallMute,
  getPreCallSpeakerMute,
  setCallSpeakerMute,
  setPendingCallMute,
  setPreCallMute,
  setPreCallSpeakerMute,
} from "../utils/callMutePreference";
import { stopAllSounds } from "../utils/callSounds";
import { getOpenIncomingCallPopups } from "../utils/callPopupLifecycle";
import {
  publishIncomingCallActionUpdate,
  reduceIncomingCallActionUpdate,
  type IncomingCallActionViewState,
} from "../utils/incomingCallActionChannel";
import { CallHistoryPage } from "./CallHistoryPage";
import { ContactsPage } from "./ContactsPage";
import { DialerPage } from "./DialerPage";
import { InlineIncomingCall } from "./IncomingCallWindow";

const desktop = vi.hoisted(() => ({
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  listenBarriers: new Map<string, Promise<void>>(),
  unlisten: vi.fn(),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({
    listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
      await desktop.listenBarriers.get(name);
      desktop.listeners.set(name, handler);
      return () => { desktop.listeners.delete(name); desktop.unlisten(); };
    },
  }),
  WebviewWindow: { getByLabel: async () => null },
}));

// Simulate window enumeration failure unless a test supplies a native window.
vi.mock("../utils/callPopupLifecycle", () => ({
  getOpenIncomingCallPopups: vi.fn(),
  closeIncomingCallPopupReliably: vi.fn(async () => true),
}));

// Native audio is outside these component/IPC-boundary regressions.
vi.mock("../utils/callSounds", () => ({
  startRingback: vi.fn(), stopRingback: vi.fn(),
  startIncomingRing: vi.fn(), stopIncomingRing: vi.fn(),
  startBusyTone: vi.fn(), stopBusyTone: vi.fn(),
  playDisconnectBeep: vi.fn(), playConnectBeep: vi.fn(),
  playDtmfClick: vi.fn(), stopAllSounds: vi.fn(),
}));

const account: Account = {
  id: "synthetic-account", label: "Synthetic SIP", server: "example.invalid", port: 5060,
  username: "1001", domain: "example.invalid", authId: "1001", displayName: "Test",
  dialingPrefix: "9", proxy: "", transport: "udp", srtp: "disabled", iceEnabled: false,
  stunServer: "", keepAlive: 0, registerRefresh: 600, publishPresence: false, enabled: true,
};
const contact: Contact = {
  id: "synthetic-contact", name: "Synthetic Contact", number: "2002", phone: "", mobile: "",
  email: "", company: "", notes: "", starred: false, presence: "unknown", avatarUrl: "",
};
const record: CallRecord = {
  id: "synthetic-record", remoteName: contact.name, remoteNumber: contact.number,
  callType: "outgoing", startedAt: "2026-01-01T10:00:00Z", durationSecs: 0, accountId: account.id,
};
const snapshotCall = (overrides: Partial<ActiveCall> = {}): ActiveCall => ({
  id: "1001",
  callId: 1001,
  remoteUri: "sip:2002@example.invalid",
  remoteName: "Synthetic Contact",
  remoteNumber: "2002",
  direction: "outgoing",
  state: "connected",
  startedAt: "2026-01-01T10:00:00Z",
  connectedAt: "2026-01-01T10:00:05Z",
  durationSecs: 10,
  isMuted: false,
  isOnHold: false,
  isRecording: false,
  isEncrypted: false,
  inConference: false,
  localVideoEnabled: false,
  remoteOfferedVideo: false,
  videoNegotiated: false,
  accountId: account.id,
  ...overrides,
});
const settings: AppSettings = {
  singleCallMode: true, theme: "dark", language: "en", startMinimized: false,
  alwaysOnTop: false, runAtStartup: false, checkUpdates: "never", timeFormat: "24h", historyShowDate: false,
  audioRingDevice: "", audioOutputDevice: "", audioInputDevice: "", micAmplification: false,
  swLevelAdjustment: false, volumeRing: 0.5, volumeOutput: 0.5, volumeInput: 0.7,
  audioCodecs: "PCMU", vad: false, ec: false, forceCodec: false, opusStereo: false, ringtone: "",
  recordingPath: "", recordingFormat: "wav", autoRecording: false, recordingButton: false,
  dtmfMethod: "auto", autoAnswer: "off", autoAnswerDelay: 0, answerHotkey: "F1",
  doNotDisturb: false, callWaiting: false, callForwarding: "no", forwardingNumber: "",
  forwardingDelay: 0, denyIncoming: "no", enableNotifications: false, enableSounds: false,
  bringToFrontOnIncoming: false, randomPopupPosition: false, sourcePort: 0, rport: true,
  rtpPortMin: 4000, rtpPortMax: 5000, dnsSrv: false, nameserver: "", enableStun: false,
  stunServer: "", handleIpChanges: false, enableSrtp: false, handleMediaButtons: false,
  headsetSupport: false, enableLogFile: false, enableLocalAccount: false, disableMessaging: false,
  multiMonitorSupport: false, sendCrashReport: false, localDtmf: false, usersDirectory: "",
  defaultListAction: "default", featureCodePickup: "", featureCodeBlindTransfer: "",
  featureCodeAttendedTransfer: "", enableFeatureCodePickup: false,
  enableFeatureCodeBlindTransfer: false, enableFeatureCodeAttendedTransfer: false,
  selectedAccountId: account.id, videoCaptureDevice: "", videoCodec: "", videoH264: false,
  videoH263: false, videoVp8: false, videoVp9: false, videoBitrate: 0,
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

// Mount real route children with the same persistent call status boundary as the
// app layout. Window chrome, native focus and audio hardware are not simulated.
function IncomingActionFeedbackProbe() {
  const [feedback, setFeedback] = useState<IncomingCallActionViewState | null>(null);
  useIncomingCallActionUpdates((update) => {
    setFeedback((current) => reduceIncomingCallActionUpdate(current, update));
  });
  return createElement(
    "span",
    { "data-testid": "incoming-action-feedback" },
    feedback
      ? `${feedback.action}:${feedback.unconfirmed ? "unconfirmed" : "active"}`
      : "clear",
  );
}

function CallRoutes() {
  const location = useLocation();
  const navigate = useNavigate();
  useAnswerHotkey();
  const inlineCalls = useSipEvents();
  return createElement(Fragment, null,
    ...inlineCalls.map(call => createElement(InlineIncomingCall, { key: call.callId, call })),
    createElement(OutgoingCallStatus, {
      showActiveCall: location.pathname !== "/",
      onReturnToCall: () => navigate("/"),
    }),
    createElement(IncomingActionFeedbackProbe),
    ...["/", "/contacts", "/history"].map((path) => createElement("button", {
      key: path, type: "button", "aria-label": `Navigate ${path}`, onClick: () => navigate(path),
    }, path)),
    createElement(Routes, null,
      createElement(Route, { path: "/", element: createElement(DialerPage) }),
      createElement(Route, { path: "/contacts", element: createElement(ContactsPage) }),
      createElement(Route, { path: "/history", element: createElement(CallHistoryPage) }),
    ),
  );
}

let renderer: ReactTestRenderer | undefined;
let setup: ReturnType<typeof deferred<number>>;
let sequence = 0;

beforeEach(() => {
  vi.useFakeTimers();
  // The real event consumer deduplicates by time; each test gets a distinct,
  // deterministic epoch rather than depending on execution speed.
  vi.setSystemTime(new Date(Date.UTC(2026, 0, 1, 12, sequence++)));
  desktop.listeners.clear();
  desktop.listenBarriers.clear();
  desktop.unlisten.mockClear();
  const storage = new Map<string, string>();
  const localStorage = {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => { storage.set(key, value); },
    removeItem: (key: string) => { storage.delete(key); },
  };
  // Minimal event/timer primitives only. Canvas painting and browser focus are
  // intentionally outside the assertions made by react-test-renderer.
  vi.stubGlobal("window", Object.assign(new EventTarget(), {
    setTimeout, clearTimeout, setInterval, clearInterval, localStorage,
    requestAnimationFrame: vi.fn(() => 1), cancelAnimationFrame: vi.fn(),
  }));
  vi.stubGlobal("document", Object.assign(new EventTarget(), { hidden: false, activeElement: null }));
  vi.stubGlobal("HTMLElement", class {});
  vi.stubGlobal("localStorage", localStorage);
  vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  vi.stubGlobal("BroadcastChannel", undefined);

  useCallStore.setState(useCallStore.getInitialState(), true);
  useAccountStore.setState({ accounts: [{ ...account }], selectedAccountId: account.id,
    registrationStatuses: { [account.id]: "registered" } });
  useAppStore.setState({ settings: { ...settings }, videoAvailable: false });
  vi.mocked(getOpenIncomingCallPopups).mockRejectedValue(new Error("Window enumeration unavailable"));
  setup = deferred<number>();
  vi.spyOn(callApi, "make").mockImplementation(() => setup.promise);
  vi.spyOn(callApi, "hangup").mockResolvedValue();
  vi.spyOn(callApi, "answer").mockResolvedValue();
  vi.spyOn(callApi, "mute").mockResolvedValue();
  vi.spyOn(callApi, "hold").mockResolvedValue();
  vi.spyOn(callApi, "setSpeakerMuted").mockResolvedValue();
  vi.spyOn(callApi, "getHistory").mockResolvedValue([{ ...record }]);
  vi.spyOn(callApi, "getActiveCalls").mockResolvedValue([]);
  vi.spyOn(callApi, "getQualityDiagnostics").mockResolvedValue([]);
  vi.spyOn(callApi, "stopRecording").mockResolvedValue();
  vi.spyOn(callApi, "pollEvents").mockResolvedValue([]);
  vi.spyOn(callApi, "startMicMonitor").mockResolvedValue();
  vi.spyOn(callApi, "stopMicMonitor").mockResolvedValue();
  vi.spyOn(callApi, "stopMicLoopback").mockResolvedValue();
  vi.spyOn(callApi, "getMicLevel").mockResolvedValue(0);
  vi.spyOn(callApi, "getSpeakerLevel").mockResolvedValue(0);
  vi.spyOn(accountApi, "getAll").mockResolvedValue([{ ...account }]);
  vi.spyOn(accountApi, "getRegistrationStatus").mockResolvedValue("registered");
  vi.spyOn(accountApi, "register").mockResolvedValue();
  vi.spyOn(contactApi, "getAll").mockResolvedValue([{ ...contact }]);
  vi.spyOn(settingsApi, "get").mockResolvedValue({ ...settings });
});

afterEach(async () => {
  await act(async () => {
    if (useCallStore.getState().outgoingAttempt) setup.reject(new Error("Synthetic test cleanup"));
    renderer?.unmount();
  });
  renderer = undefined;
  expect(desktop.listeners.size).toBe(0);
  vi.clearAllTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

async function mountAt(path: string) {
  await act(async () => {
    renderer = create(createElement(MemoryRouter, {
      initialEntries: [path],
    }, createElement(CallRoutes)));
  });
}

async function flushAsyncWork() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

function button(label: string | RegExp): ReactTestInstance {
  const matches = renderer!.root.findAll((node) => node.type === "button" &&
    (typeof label === "string" ? node.props["aria-label"] === label : label.test(node.props["aria-label"] ?? "")));
  expect(matches, `Button ${String(label)}`).toHaveLength(1);
  return matches[0];
}

async function click(label: string | RegExp) {
  const target = button(label);
  expect(target.props.disabled).not.toBe(true);
  await act(async () => { target.props.onClick(); });
}

function textContent(node: ReactTestInstance): string {
  return node.children.map((child) => typeof child === "string" ? child : textContent(child)).join("");
}

function incomingActionFeedback(): string {
  return textContent(
    renderer!.root.findByProps({ "data-testid": "incoming-action-feedback" }),
  );
}

async function placeCall(path: string, repeat = false) {
  if (path === "/") {
    await act(async () => {
      const input = renderer!.root.findByProps({ "aria-label": "Phone number" });
      input.props.onChange({ currentTarget: { value: "2002", selectionStart: 4, selectionEnd: 4 } });
    });
    const target = button("Call");
    await act(async () => {
      target.props.onClick();
      if (repeat) target.props.onClick();
    });
  } else {
    const target = button(/^Call Synthetic Contact at /);
    await act(async () => {
      target.props.onClick();
      if (repeat && path === "/contacts") target.props.onClick();
    });
    if (path === "/history") {
      const form = renderer!.root.findByType("form");
      await act(async () => {
        form.props.onSubmit({ preventDefault: vi.fn() });
        if (repeat) form.props.onSubmit({ preventDefault: vi.fn() });
      });
    }
  }
}

async function emitState(callId: number, state: string, mediaSecurity?: ActiveCall["mediaSecurity"]) {
  await act(async () => {
    const listener = desktop.listeners.get("sip-call-state");
    expect(listener).toBeDefined();
    listener!({ payload: { callId, state, mediaSecurity } });
  });
}

it.each([
  [/^Call Synthetic Contact at /, "Call Number"],
  ["History settings", "History Settings"],
] as const)("exposes a modal host outside any form for incoming actions in %s", async (trigger, title) => {
  await mountAt("/history");
  await click(trigger);
  const dialog = renderer!.root.findByProps({ role: "dialog", "aria-modal": "true" });
  expect(dialog.type).toBe("div");
  expect(textContent(dialog)).toContain(title);
  expect(dialog.findAllByType("form")).toHaveLength(title === "Call Number" ? 1 : 0);
  expect(callApi.make).not.toHaveBeenCalled();
  await click(`Close ${title}`);
  expect(renderer!.root.findAllByProps({ role: "dialog" })).toHaveLength(0);
});

it("opens the saved report for the selected call from history while SIP is offline", async () => {
  useAccountStore.getState().updateRegistrationStatus(account.id, "unregistered");
  const read = vi.spyOn(callApi, "getCompletedCallReport").mockResolvedValue(null);
  await mountAt("/history");
  await click(/^View details for /);
  expect(read).not.toHaveBeenCalled();
  const dialog = renderer!.root.findByProps({ role: "dialog" });
  const viewReport = dialog.findByProps({ "aria-expanded": false });
  await act(async () => { viewReport.props.onClick(); });
  expect(read).toHaveBeenCalledWith(record.id);
  expect(textContent(dialog)).toContain("No report was saved for this call.");
  expect(callApi.make).not.toHaveBeenCalled();
});

describe("CT-01 outgoing call interactions", () => {
  it("preserves a TLS error through all three startup registration polls", async () => {
    vi.mocked(accountApi.getRegistrationStatus).mockResolvedValue("unregistered");
    await mountAt("/");
    const message = "TLS connection closed. Reconnect to continue.";
    await act(async () => {
      desktop.listeners.get("sip-reg-status")!({ payload: { accountId: account.id, status: "error", message } });
      await vi.advanceTimersByTimeAsync(5000);
    });
    expect(accountApi.getRegistrationStatus).toHaveBeenCalledTimes(3);
    expect(useAccountStore.getState().getStatus(account.id)).toEqual({ error: { message } });
  });

  it.each(["before", "after"])("shows a secure audio failure arriving %s make resolves", async (timing) => {
    await mountAt("/");
    await placeCall("/");
    const event = { state: "disconnected", mediaError: "secureAudioNegotiationFailed" };
    const fail = async (callId: number) => {
      await act(async () => {
        desktop.listeners.get("sip-call-state")!({ payload: { ...event, callId } });
      });
    };
    await fail(1003);
    expect(useCallStore.getState().callActionError).toBeNull();
    if (timing === "after") await act(async () => { setup.resolve(1002); });
    await fail(1002);
    if (timing === "before") {
      expect(useCallStore.getState().callActionError).toBeNull();
      await act(async () => { setup.resolve(1002); });
    }
    await click("Navigate /contacts");
    expect(textContent(renderer!.root)).toContain("Check that your PBX supports mandatory SDES-SRTP and G.711.");
    expect(textContent(renderer!.root)).not.toContain("The call ended before setup completed.");
    await click("Dismiss call error");
    expect(useCallStore.getState().callActionError).toBeNull();
  });

  it("keeps a single unencrypted label when switching between the dialer and the compact call bar", async () => {
    await mountAt("/");
    await placeCall("/");
    await act(async () => { setup.resolve(1001); });
    await emitState(1001, "connected", "udpRtp");
    expect(textContent(renderer!.root).match(/Unencrypted/g)).toHaveLength(1);
    await click("Navigate /contacts");
    expect(textContent(renderer!.root).match(/Unencrypted/g)).toHaveLength(1);
    await click("Return to call");
    expect(textContent(renderer!.root).match(/Unencrypted/g)).toHaveLength(1);
    await emitState(1001, "disconnected");
    expect(textContent(renderer!.root)).not.toContain("Unencrypted");
  });

  it("binds security to the exact early event and retains it on hold across navigation", async () => {
    await mountAt("/");
    await placeCall("/");
    await emitState(2001, "connected", "tlsRtp");
    await emitState(1001, "connected", "tlsSrtp");
    await act(async () => { setup.resolve(1001); });
    expect(useCallStore.getState().activeCalls[0]).toMatchObject({
      callId: 1001, mediaSecurity: "tlsSrtp", isEncrypted: true,
    });
    expect(textContent(renderer!.root).match(/TLS \+ SRTP/g)).toHaveLength(1);
    await emitState(1001, "onHold");
    await click("Navigate /contacts");
    expect(textContent(renderer!.root).match(/TLS \+ SRTP/g)).toHaveLength(1);
    await emitState(1001, "disconnected");
    expect(textContent(renderer!.root)).not.toContain("TLS + SRTP");
  });

  it.each(["/", "/contacts", "/history"])("starts one controlled call from %s and offers Hang up", async (path) => {
    await mountAt(path);
    await placeCall(path, true);
    expect(callApi.make).toHaveBeenCalledTimes(1);
    expect(callApi.make).toHaveBeenCalledWith("2002", account.id, false);
    expect(useCallStore.getState().outgoingAttempt?.number).toBe("2002");
    expect(button("Cancel outgoing call").props.disabled).not.toBe(true);
    await act(async () => { setup.resolve(1001); });
    expect(useCallStore.getState().outgoingAttempt).toBeNull();
    expect(useCallStore.getState().activeCalls).toHaveLength(1);
    const hangup = deferred<void>();
    vi.mocked(callApi.hangup).mockReturnValueOnce(hangup.promise);
    const endButton = button("Hang up");
    await act(async () => { endButton.props.onClick(); endButton.props.onClick(); });
    expect(callApi.hangup).toHaveBeenCalledTimes(1);
    expect(callApi.hangup).toHaveBeenCalledWith(1001, undefined);
    expect(button("Hang up").props.disabled).toBe(true);
    await act(async () => { hangup.resolve(); });
    expect(button("Hang up").props.disabled).not.toBe(true);
    expect(accountApi.register).not.toHaveBeenCalled();
  });

  it("keeps pending and its Cancel control after a page unmount and blocks repeated entry", async () => {
    await mountAt("/");
    await placeCall("/", true);
    const requestId = useCallStore.getState().outgoingAttempt?.requestId;
    await click("Navigate /contacts");
    expect(button("Cancel outgoing call").props.disabled).not.toBe(true);
    expect(useCallStore.getState().outgoingAttempt?.requestId).toBe(requestId);
    expect(button(/^Call Synthetic Contact at /).props.disabled).toBe(true);
    await click("Navigate /history");
    await click("Navigate /");
    expect(callApi.make).toHaveBeenCalledTimes(1);
    await click("Cancel outgoing call");
    expect(useCallStore.getState().outgoingAttempt?.phase).toBe("cancelling");
    await act(async () => { setup.resolve(1002); });
    expect(callApi.hangup).toHaveBeenCalledTimes(1);
    expect(callApi.hangup).toHaveBeenCalledWith(1002, undefined);
    expect(useCallStore.getState().activeCalls).toHaveLength(1);
    await emitState(1002, "disconnected");
    await act(async () => { await vi.advanceTimersByTimeAsync(1600); });
    expect(useCallStore.getState().activeCalls).toHaveLength(0);
  });

  it("merges early and duplicate events with the returned call and guards dialing controls", async () => {
    await mountAt("/");
    await placeCall("/");
    await emitState(9000, "connected");
    await emitState(1003, "dialing");
    await emitState(1003, "early");
    expect(useCallStore.getState().activeCalls).toHaveLength(0);
    await act(async () => { setup.resolve(1003); });
    await emitState(1003, "early");
    expect(useCallStore.getState().activeCalls.map((call) => [call.callId, call.state])).toEqual([[1003, "early"]]);
    expect(button("Microphone on").props.disabled).toBe(true);
    expect(button("Hold").props.disabled).toBe(true);
    expect(button("Hang up").props.disabled).not.toBe(true);
    expect(callApi.mute).not.toHaveBeenCalled();
    expect(callApi.hold).not.toHaveBeenCalled();
    await emitState(1003, "connected");
    expect(button("Microphone on").props.disabled).not.toBe(true);
    expect(button("Hold").props.disabled).not.toBe(true);
  });

  it("does not resurrect a call that ended before invoke returned, even after terminal cleanup", async () => {
    await mountAt("/contacts");
    await placeCall("/contacts");
    await emitState(1004, "dialing");
    await emitState(1004, "disconnected");
    await act(async () => { await vi.advanceTimersByTimeAsync(1600); });
    await act(async () => { setup.resolve(1004); });
    expect(useCallStore.getState().outgoingAttempt).toBeNull();
    expect(useCallStore.getState().activeCalls).toHaveLength(0);
    expect(renderer!.root.findAllByProps({ "aria-label": "Hang up" })).toHaveLength(0);
    expect(callApi.hangup).not.toHaveBeenCalled();
  });

  it.each(["/contacts", "/history"])("shows a new call from %s while the previous ended call awaits cleanup", async (path) => {
    const firstCallId = path === "/contacts" ? 1101 : 1201;
    const nextCallId = firstCallId + 1;
    await mountAt("/");
    await placeCall("/");
    await act(async () => { setup.resolve(firstCallId); });
    await emitState(firstCallId, "disconnected");
    expect(useCallStore.getState().activeCalls[0]?.state).toBe("disconnected");

    setup = deferred<number>();
    await click(`Navigate ${path}`);
    await placeCall(path);
    await act(async () => { setup.resolve(nextCallId); });
    expect(useCallStore.getState().activeCalls.map((call) => call.callId)).toEqual([firstCallId, nextCallId]);
    expect(callApi.make).toHaveBeenCalledTimes(2);
    await click("Hang up");
    expect(callApi.hangup).toHaveBeenCalledTimes(1);
    expect(callApi.hangup).toHaveBeenCalledWith(nextCallId, undefined);

    await act(async () => { await vi.advanceTimersByTimeAsync(1600); });
    expect(useCallStore.getState().activeCalls.map((call) => call.callId)).toEqual([nextCallId]);
    expect(button("Hang up").props.disabled).not.toBe(true);
  });

  it("reports setup rejection after navigation, clears pending and permits a fresh attempt", async () => {
    await mountAt("/contacts");
    await placeCall("/contacts");
    await click("Navigate /");
    await act(async () => { setup.reject(new Error("Synthetic backend failure")); });
    expect(useCallStore.getState().outgoingAttempt).toBeNull();
    const alerts = renderer!.root.findAllByProps({ role: "alert" });
    expect(alerts).toHaveLength(1);
    expect(textContent(alerts[0])).toContain("Cannot make call");
    setup = deferred<number>();
    await placeCall("/");
    expect(callApi.make).toHaveBeenCalledTimes(2);
    await act(async () => { setup.resolve(1005); });
    expect(useCallStore.getState().activeCalls).toHaveLength(1);
  });

  it("shows timeout without enabling a second call, then preserves Hang up after cancellation fails", async () => {
    await mountAt("/contacts");
    await placeCall("/contacts");
    await click("Navigate /contacts");
    await act(async () => { await vi.advanceTimersByTimeAsync(OUTGOING_SETUP_TIMEOUT_MS); });
    expect(useCallStore.getState().outgoingAttempt?.phase).toBe("timedOut");
    expect(button(/^Call Synthetic Contact at /).props.disabled).toBe(true);
    expect(renderer!.root.findAllByProps({ role: "alert" })).toHaveLength(1);
    vi.mocked(callApi.hangup).mockRejectedValueOnce(new Error("Synthetic hangup failure"));
    await act(async () => { setup.resolve(1006); });
    expect(callApi.make).toHaveBeenCalledTimes(1);
    expect(callApi.hangup).toHaveBeenCalledTimes(1);
    expect(callApi.hangup).toHaveBeenCalledWith(1006, "application");
    expect(button("Hang up").props.disabled).not.toBe(true);
    await click("Hang up");
    expect(callApi.hangup).toHaveBeenCalledTimes(2);
    expect(callApi.hangup).toHaveBeenLastCalledWith(1006, undefined);
  });

  it("applies selected microphone and speaker mute as soon as the returned call ID is available", async () => {
    await mountAt("/");
    await click("Microphone on for the next call");
    await click("Speaker on for the next call");
    await placeCall("/");
    await act(async () => { setup.resolve(1007); });
    expect(useCallStore.getState().activeCalls[0]?.state).toBe("dialing");
    expect(callApi.mute).toHaveBeenCalledWith(1007, true);
    expect(callApi.setSpeakerMuted).toHaveBeenCalledWith(1007, true);
    expect(button("Microphone muted").props["aria-pressed"]).toBe(true);
    expect(button("Speaker muted").props["aria-pressed"]).toBe(true);
  });

  it("reports startup mute failure without showing a falsely muted microphone", async () => {
    await mountAt("/");
    await click("Microphone on for the next call");
    vi.mocked(callApi.mute).mockRejectedValueOnce(new Error("Synthetic mute failure"));
    await placeCall("/");
    await act(async () => { setup.resolve(1008); });
    expect(callApi.mute).toHaveBeenCalledWith(1008, true);
    expect(useCallStore.getState().activeCalls[0]?.isMuted).toBe(false);
    expect(getPreCallMute()).toBe(true);
    expect(button("Microphone on").props["aria-pressed"]).toBe(false);
    const alerts = renderer!.root.findAllByProps({ role: "alert" });
    expect(alerts).toHaveLength(1);
    expect(textContent(alerts[0])).toContain("Could not change");
  });

  it("preserves the next-call speaker preference when startup speaker mute fails", async () => {
    await mountAt("/");
    await click("Speaker on for the next call");
    vi.mocked(callApi.setSpeakerMuted).mockRejectedValueOnce(new Error("Synthetic speaker mute failure"));
    await placeCall("/");
    await act(async () => { setup.resolve(1010); });
    expect(callApi.setSpeakerMuted).toHaveBeenCalledWith(1010, true);
    expect(getCallSpeakerMute(1010)).toBe(false);
    expect(getPreCallSpeakerMute()).toBe(true);
    expect(button("Speaker on").props["aria-pressed"]).toBe(false);
    const alerts = renderer!.root.findAllByProps({ role: "alert" });
    expect(alerts).toHaveLength(1);
    expect(textContent(alerts[0])).toContain("Could not change");
  });

  it("removes mounted subscriptions and timers and ignores a queued event after unmount", async () => {
    await mountAt("/");
    const queuedEvent = desktop.listeners.get("sip-call-state")!;
    expect(desktop.listeners.size).toBeGreaterThan(0);
    await act(async () => { renderer!.unmount(); });
    renderer = undefined;
    expect(desktop.listeners.size).toBe(0);
    expect(desktop.unlisten).toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
    const previous = useCallStore.getState();
    queuedEvent({ payload: { callId: 1009, state: "connected" } });
    expect(useCallStore.getState()).toBe(previous);
  });

  it.each(["/", "/contacts", "/history"])("rejects an offline account through the visible %s action without auto-registration", async (path) => {
    useAccountStore.setState({ registrationStatuses: { [account.id]: "unregistered" } });
    await mountAt(path);
    await placeCall(path);
    expect(callApi.make).not.toHaveBeenCalled();
    expect(accountApi.register).not.toHaveBeenCalled();
    expect(useCallStore.getState().outgoingAttempt).toBeNull();
    if (path === "/") {
      expect(button("Call").props.disabled).toBe(true);
      expect(button("Call").props.title).toContain("Account offline. Use the status control above");
      expect(renderer!.root.findAllByProps({ role: "status" }).some(node => textContent(node).includes("Account offline"))).toBe(false);
    } else {
      const alerts = renderer!.root.findAllByProps({ role: "alert" });
      expect(alerts).toHaveLength(1);
      expect(textContent(alerts[0])).toContain("offline");
    }
  });
});

describe("CT-02 active-call recovery", () => {
  it("applies pre-call mutes once when snapshots discover and establish an incoming call before push", async () => {
    setPreCallMute(true);
    setPreCallSpeakerMute(true);
    const ringing = snapshotCall({ callId: 1515, direction: "incoming", state: "ringing", connectedAt: null });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([ringing]);
    await mountAt("/history");
    expect(getPendingCallMute(1515)).toBe(true);
    expect(getCallSpeakerMute(1515)).toBe(true);
    setPreCallMute(false);
    setPreCallSpeakerMute(false);
    await act(async () => {
      desktop.listeners.get("sip-incoming-call")!({ payload: ringing });
      await vi.advanceTimersByTimeAsync(500);
    });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([{ ...ringing, state: "connected" }]);
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    await emitState(1515, "connected");
    expect(vi.mocked(callApi.mute).mock.calls).toEqual([[1515, true]]);
    expect(vi.mocked(callApi.setSpeakerMuted).mock.calls).toEqual([[1515, true]]);
    expect(getPendingCallMute(1515)).toBe(false);
    expect(getCallSpeakerMute(1515)).toBe(true);
  });

  it("waits for critical listeners before the first poll and snapshot", async () => {
    const callStateReady = deferred<void>();
    const incomingReady = deferred<void>();
    desktop.listenBarriers.set("sip-call-state", callStateReady.promise);
    desktop.listenBarriers.set("sip-incoming-call", incomingReady.promise);

    await mountAt("/");
    expect(callApi.pollEvents).not.toHaveBeenCalled();
    expect(callApi.getActiveCalls).not.toHaveBeenCalled();

    callStateReady.resolve();
    await flushAsyncWork();
    expect(callApi.pollEvents).not.toHaveBeenCalled();

    incomingReady.resolve();
    await flushAsyncWork();
    expect(callApi.pollEvents).toHaveBeenCalledTimes(1);
    expect(callApi.getActiveCalls).toHaveBeenCalledTimes(1);
  });

  it("uses a fresh empty snapshot to remove a local ghost", async () => {
    useCallStore.getState().addActiveCall(snapshotCall({ state: "connected" }));

    await mountAt("/");

    expect(useCallStore.getState().activeCalls).toEqual([]);
  });

  it("restores a backend call while the frontend is idle", async () => {
    const recovered = snapshotCall({ callId: 2002, id: "2002", state: "connected", mediaSecurity: "tlsRtp" });
    vi.mocked(callApi.getActiveCalls).mockResolvedValueOnce([recovered]);

    await mountAt("/");

    expect(useCallStore.getState().activeCalls).toEqual([recovered]);
    expect(textContent(renderer!.root)).toContain("Audio unencrypted");
    expect(button("Hang up")).toBeDefined();
  });

  it("keeps a timed-out Hang up visibly blocked until an empty snapshot proves termination", async () => {
    const liveCall = snapshotCall();
    const backend = deferred<void>();
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([liveCall]);
    vi.mocked(callApi.hangup).mockReturnValueOnce(backend.promise);
    setPendingCallMute(liveCall.callId, true);
    setCallSpeakerMute(liveCall.callId, true);

    await mountAt("/");
    await click("Hang up");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(15_000);
    });

    const unconfirmedButton = button(/Hang up result unconfirmed/);
    expect(unconfirmedButton.props.disabled).toBe(true);
    expect(unconfirmedButton.props["aria-busy"]).toBe(false);
    await act(async () => { unconfirmedButton.props.onClick(); });
    expect(callApi.hangup).toHaveBeenCalledTimes(1);

    vi.mocked(callApi.getActiveCalls).mockResolvedValue([]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(useCallStore.getState().activeCalls).toEqual([]);
    expect(useCallStore.getState().hangupUnconfirmedCallIds).toEqual([]);
    expect(getPendingCallMute(liveCall.callId)).toBe(false);
    expect(getCallSpeakerMute(liveCall.callId)).toBe(false);
    expect(stopAllSounds).toHaveBeenCalled();
    backend.resolve();
    await flushAsyncWork();
  });

  it("sends the configured main-window shortcut as the answer source", async () => {
    const ringing = snapshotCall({ direction: "incoming", state: "ringing", connectedAt: null });
    setPreCallMute(true);
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([ringing]);
    await mountAt("/");
    await act(async () => {
      window.dispatchEvent(Object.assign(new Event("keydown", { cancelable: true }), { key: settings.answerHotkey }));
    });
    expect(vi.mocked(callApi.answer).mock.calls).toEqual([
      [ringing.callId, false, "hotkey", { microphoneMuted: true, speakerMuted: false }],
    ]);
  });

  it("keeps only the emergency card actionable when popup discovery fails", async () => {
    const ringing = snapshotCall({ direction: "incoming", state: "ringing", connectedAt: null });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([ringing]);
    await mountAt("/");
    expect(button("Call").props.disabled).toBe(true);
    expect(button("Answer").props.disabled).toBe(false);
    expect(button("Decline").props.disabled).toBe(false);
    expect(button("Transfer call").props.disabled).toBe(false);
    expect(renderer!.root.findAllByProps({ "aria-label": "Answer incoming call" })).toHaveLength(0);
    await click("Answer");
    expect(callApi.answer).toHaveBeenCalledTimes(1);
  });

  it("keeps the original call controls when another incoming call has a native window", async () => {
    const ringing = snapshotCall({ callId: 1002, id: "1002", direction: "incoming", state: "ringing", connectedAt: null });
    const popup = { label: "incoming-call-1002", close: vi.fn(async () => {}), onMoved: vi.fn(async () => vi.fn()) };
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map([[ringing.callId, popup]]));
    const original = snapshotCall();
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([ringing, original]);
    await mountAt("/");
    expect(renderer!.root.findAllByProps({ "aria-label": "Answer incoming call" })).toHaveLength(0);
    await click("Hang up");
    expect(vi.mocked(callApi.hangup).mock.calls).toEqual([[original.callId, undefined]]);
    expect(callApi.answer).not.toHaveBeenCalled();
  });

  it("keeps a cross-window answer pending in the main UI until the connected SIP event", async () => {
    const ringing = snapshotCall({ direction: "incoming", state: "ringing", connectedAt: null });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([ringing]);
    vi.mocked(callApi.answer).mockRejectedValueOnce(`Call ${ringing.callId} answer is already in progress`);
    await mountAt("/");
    await click("Answer");
    expect(button(/Answer result unconfirmed/).props.disabled).toBe(true);
    expect(JSON.stringify(renderer!.toJSON())).not.toContain("Answer Failed");
    expect(incomingActionFeedback()).toBe("answer:active");
    await emitState(ringing.callId, "connected");
    expect(incomingActionFeedback()).toBe("clear");
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);
    expect(button("Hang up").props.disabled).not.toBe(true);
  });

  it.each(["/", "/history"])("keeps native incoming actions out of %s through connecting and ignores late sibling feedback", async path => {
    const ringing = snapshotCall({ direction: "incoming", state: "ringing", connectedAt: null });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([ringing]);
    const popup = { label: "incoming-call-1001", close: vi.fn(async () => {}), onMoved: vi.fn(async () => vi.fn()) };
    vi.mocked(getOpenIncomingCallPopups).mockResolvedValue(new Map([[ringing.callId, popup]]));
    await mountAt(path);
    const assertNoIncomingControls = () => {
      const actions = renderer!.root.findAll(node => node.type === "button" &&
        /^(Answer|Decline|Transfer|Hang up)/.test(node.props["aria-label"] ?? node.props.title ?? ""));
      expect(actions).toHaveLength(0);
    };
    assertNoIncomingControls();
    if (path === "/") expect(button("Call").props.disabled).toBe(true);
    await emitState(ringing.callId, "connecting");
    assertNoIncomingControls();
    const answerStatus = () => renderer!.root.find(node =>
      node.props.role === "status" && textContent(node).includes("Answer"));
    expect(answerStatus().props["aria-busy"]).toBe(true);
    const feedback = (phase: "pending" | "unconfirmed") => act(async () => {
      publishIncomingCallActionUpdate({ callId: ringing.callId, action: "answer", phase });
    });
    await feedback("pending");
    assertNoIncomingControls();
    expect(answerStatus().props["aria-busy"]).toBe(true);
    await feedback("unconfirmed");
    assertNoIncomingControls();
    expect(answerStatus().props["aria-busy"]).toBe(false);
    expect(renderer!.root.findAllByProps({ role: "status" }).some(node => textContent(node).includes("Answer result unconfirmed"))).toBe(true);
    await emitState(ringing.callId, "connected");
    await feedback("pending");
    await feedback("unconfirmed");
    expect(renderer!.root.findAllByProps({ role: "status" }).some(node => textContent(node).includes("Answer result unconfirmed"))).toBe(false);
    await click("Hang up");
    expect(vi.mocked(callApi.hangup).mock.calls).toEqual([[ringing.callId, undefined]]);
    expect(callApi.answer).not.toHaveBeenCalled();
  });

  it("ignores a removed call's pending answer in idle controls and during the next incoming call", async () => {
    const first = snapshotCall({ direction: "incoming", state: "ringing", connectedAt: null });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([first]);
    await mountAt("/");
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([]);
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    const pending = (callId: number) => act(async () => { publishIncomingCallActionUpdate({ callId, action: "answer", phase: "pending" }); });
    await pending(first.callId);
    expect(button("Call")).toBeDefined();

    const next = { ...first, id: "2003", callId: 2003 };
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([next]);
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    await pending(first.callId);
    await act(async () => {
      publishIncomingCallActionUpdate({ callId: first.callId, action: "answer", phase: "failed", message: "Previous call failed." });
    });
    expect(renderer!.root.findAllByProps({ role: "alert" })).toHaveLength(0);
    expect(button("Answer").props.disabled).toBe(false);
    await pending(next.callId);
    await pending(first.callId);
    const busy = button("Answer");
    expect(busy.props["aria-busy"]).toBe(true);
    await act(async () => { busy.props.onClick(); });
    expect(callApi.answer).not.toHaveBeenCalled();
    await act(async () => { publishIncomingCallActionUpdate({ callId: next.callId, action: "answer", phase: "failed", message: "Could not open the call audio devices." }); });
    expect(textContent(renderer!.root.findByProps({ role: "alert" }))).toContain("Could not open the call audio devices.");
    await click("Answer");
    expect(callApi.answer).toHaveBeenCalledWith(next.callId, false, undefined, { microphoneMuted: false, speakerMuted: false });
  });

  it("keeps a timed-out Answer blocked through connecting until an established snapshot", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const ringing = snapshotCall({
      id: "2004",
      callId: 2004,
      direction: "incoming",
      state: "ringing",
      connectedAt: null,
    });
    const backend = deferred<void>();
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([ringing]);
    vi.mocked(callApi.answer).mockReturnValueOnce(backend.promise);

    await mountAt("/");
    await click("Answer");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(15_000);
    });

    const unconfirmedButton = button(/Answer result unconfirmed/);
    expect(unconfirmedButton.props.disabled).toBe(true);
    expect(unconfirmedButton.props["aria-busy"]).toBe(false);
    await act(async () => { unconfirmedButton.props.onClick(); });
    expect(callApi.answer).toHaveBeenCalledTimes(1);

    vi.mocked(callApi.getActiveCalls).mockResolvedValue([
      { ...ringing, state: "connecting" },
    ]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([ringing.callId]);
    expect(button(/Answer result unconfirmed/).props.disabled).toBe(true);

    vi.mocked(callApi.getActiveCalls).mockResolvedValue([
      { ...ringing, state: "connected", connectedAt: "2026-01-01T10:00:05Z" },
    ]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([]);
    expect(button("Hang up")).toBeDefined();
    backend.resolve();
    await flushAsyncWork();
  });

  it("clears shared Answer feedback when an authoritative connected event closes the popup", async () => {
    const ringing = snapshotCall({
      direction: "incoming",
      state: "ringing",
      connectedAt: null,
    });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([ringing]);
    await mountAt("/");

    await act(async () => {
      publishIncomingCallActionUpdate({
        callId: ringing.callId,
        action: "answer",
        phase: "unconfirmed",
        message: "Answer result unconfirmed.",
      });
    });
    expect(incomingActionFeedback()).toBe("answer:unconfirmed");

    await emitState(ringing.callId, "connected");
    expect(incomingActionFeedback()).toBe("clear");
  });

  it("clears matching Decline feedback on authoritative snapshot removal", async () => {
    const ringing = snapshotCall({
      direction: "incoming",
      state: "ringing",
      connectedAt: null,
    });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([ringing]);
    await mountAt("/");

    await act(async () => {
      publishIncomingCallActionUpdate({
        callId: ringing.callId,
        action: "decline",
        phase: "unconfirmed",
        message: "Decline result unconfirmed.",
      });
    });
    expect(incomingActionFeedback()).toBe("decline:unconfirmed");

    vi.mocked(callApi.getActiveCalls).mockResolvedValue([]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(incomingActionFeedback()).toBe("clear");
  });

  it("keeps a timed-out Hold visibly blocked until snapshot fields prove the target", async () => {
    const liveCall = snapshotCall();
    const backend = deferred<void>();
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([liveCall]);
    vi.mocked(callApi.hold).mockReturnValueOnce(backend.promise);

    await mountAt("/");
    await click("Hold");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(CALL_ACTION_PENDING_TIMEOUT_MS);
    });

    expect(useCallStore.getState().callControlUnconfirmed).toEqual({ "1001:hold": true });
    const unconfirmedButton = button(/Hold result unconfirmed/);
    expect(unconfirmedButton.props.disabled).toBe(true);
    expect(unconfirmedButton.props["aria-busy"]).toBe(false);
    await act(async () => { unconfirmedButton.props.onClick(); });
    expect(callApi.hold).toHaveBeenCalledTimes(1);

    vi.mocked(callApi.getActiveCalls).mockResolvedValue([
      { ...liveCall, state: "onHold", isOnHold: true },
    ]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(useCallStore.getState().callControlUnconfirmed).toEqual({});
    expect(button("Resume")).toBeDefined();
    backend.resolve();
    await flushAsyncWork();
  });

  it.each([
    ["same-call", 1001],
    ["unrelated", 9090],
  ] as const)(
    "keeps a pending mute guard through a %s state event until backend rejection",
    async (_eventKind, eventCallId) => {
      const liveCall = snapshotCall();
      const backend = deferred<void>();
      vi.mocked(callApi.getActiveCalls).mockResolvedValue([liveCall]);
      vi.mocked(callApi.mute).mockReturnValueOnce(backend.promise);

      await mountAt("/");
      await click("Microphone on");
      expect(useCallStore.getState().activeCalls[0]?.isMuted).toBe(true);
      await emitState(eventCallId, "connected");

      backend.reject(new Error("Synthetic mute rejection"));
      await flushAsyncWork();
      expect(callApi.mute).toHaveBeenCalledTimes(1);
      expect(useCallStore.getState().activeCalls[0]?.isMuted).toBe(false);
      expect(useCallStore.getState().callControlPending).toEqual({});
      expect(useCallStore.getState().callControlUnconfirmed).toEqual({});
      expect(useCallStore.getState().callActionError).toContain("Could not change");
    },
  );

  it("keeps an event received while an older snapshot is in flight", async () => {
    const snapshot = deferred<ActiveCall[]>();
    vi.mocked(callApi.getActiveCalls).mockReturnValueOnce(snapshot.promise);
    useCallStore.getState().addActiveCall(
      snapshotCall({ state: "dialing", connectedAt: null }),
    );

    await mountAt("/");
    expect(callApi.getActiveCalls).toHaveBeenCalledTimes(1);
    await emitState(1001, "connected");
    snapshot.resolve([
      snapshotCall({ state: "dialing", connectedAt: null }),
    ]);
    await flushAsyncWork();

    expect(useCallStore.getState().activeCalls[0]?.state).toBe("connected");
  });

  it("does not overlap recovery cycles while a poll or snapshot is unresolved", async () => {
    const polledEvents = deferred<Awaited<ReturnType<typeof callApi.pollEvents>>>();
    const snapshot = deferred<ActiveCall[]>();
    vi.mocked(callApi.pollEvents).mockReturnValueOnce(polledEvents.promise);
    vi.mocked(callApi.getActiveCalls).mockReturnValueOnce(snapshot.promise);

    await mountAt("/");
    await vi.advanceTimersByTimeAsync(20_000);
    expect(callApi.pollEvents).toHaveBeenCalledTimes(1);
    expect(callApi.getActiveCalls).not.toHaveBeenCalled();

    polledEvents.resolve([]);
    await flushAsyncWork();
    expect(callApi.getActiveCalls).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(callApi.pollEvents).toHaveBeenCalledTimes(1);

    snapshot.resolve([]);
    await flushAsyncWork();
  });

  it("does not start a snapshot when unmounted during an unresolved poll", async () => {
    const polledEvents = deferred<Awaited<ReturnType<typeof callApi.pollEvents>>>();
    vi.mocked(callApi.pollEvents).mockReturnValueOnce(polledEvents.promise);

    await mountAt("/");
    expect(callApi.pollEvents).toHaveBeenCalledTimes(1);
    await act(async () => {
      renderer!.unmount();
    });
    renderer = undefined;

    polledEvents.resolve([]);
    await flushAsyncWork();
    expect(callApi.getActiveCalls).not.toHaveBeenCalled();
    expect(useCallStore.getState().activeCalls).toEqual([]);
    expect(desktop.listeners.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("ignores late listener and snapshot completion after unmount", async () => {
    const callStateReady = deferred<void>();
    const incomingReady = deferred<void>();
    desktop.listenBarriers.set("sip-call-state", callStateReady.promise);
    desktop.listenBarriers.set("sip-incoming-call", incomingReady.promise);

    await mountAt("/");
    await act(async () => {
      renderer!.unmount();
    });
    renderer = undefined;
    callStateReady.resolve();
    incomingReady.resolve();
    await flushAsyncWork();
    expect(callApi.pollEvents).not.toHaveBeenCalled();
    expect(callApi.getActiveCalls).not.toHaveBeenCalled();
    expect(desktop.listeners.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);

    const snapshot = deferred<ActiveCall[]>();
    vi.mocked(callApi.getActiveCalls).mockReturnValueOnce(snapshot.promise);
    await mountAt("/");
    expect(callApi.getActiveCalls).toHaveBeenCalledTimes(1);
    await act(async () => {
      renderer!.unmount();
    });
    renderer = undefined;
    snapshot.resolve([snapshotCall()]);
    await flushAsyncWork();
    expect(useCallStore.getState().activeCalls).toEqual([]);
    expect(desktop.listeners.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("CT-03 disabled local recording policy", () => {
  it("keeps a legacy auto-record preference inactive across connect, resume, duplicate events, and recovery", async () => {
    const connectedCall = snapshotCall({ isRecording: false });
    useAppStore.setState({
      settings: { ...settings, autoRecording: true },
      videoAvailable: false,
    });
    vi.mocked(settingsApi.get).mockResolvedValue({
      ...settings,
      autoRecording: true,
    });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([connectedCall]);

    await mountAt("/");
    expect(useCallStore.getState().activeCalls[0]?.isRecording).toBe(false);

    await emitState(connectedCall.callId, "connected");
    await emitState(connectedCall.callId, "connected");
    await emitState(connectedCall.callId, "onHold");
    await emitState(connectedCall.callId, "connected");
    expect(useCallStore.getState().activeCalls[0]?.isRecording).toBe(false);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(callApi.getActiveCalls).toHaveBeenCalledTimes(2);
    expect(useCallStore.getState().activeCalls[0]?.isRecording).toBe(false);
  });

  it("retains terminal cleanup for a legacy call already marked as recording", async () => {
    const legacyRecording = snapshotCall({ isRecording: true });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([legacyRecording]);

    await mountAt("/");
    await emitState(legacyRecording.callId, "disconnected");
    await flushAsyncWork();

    expect(callApi.stopRecording).toHaveBeenCalledTimes(1);
    expect(callApi.stopRecording).toHaveBeenCalledWith(legacyRecording.callId);
    expect(useCallStore.getState().activeCalls[0]?.isRecording).toBe(false);
  });

  it("clears legacy recording state even when terminal stop cleanup rejects", async () => {
    const legacyRecording = snapshotCall({ isRecording: true });
    vi.mocked(callApi.getActiveCalls).mockResolvedValue([legacyRecording]);
    vi.mocked(callApi.stopRecording).mockRejectedValueOnce(
      new Error("Synthetic stop failure"),
    );
    vi.spyOn(console, "warn").mockImplementation(() => undefined);

    await mountAt("/");
    await emitState(legacyRecording.callId, "disconnected");
    await flushAsyncWork();

    expect(callApi.stopRecording).toHaveBeenCalledWith(legacyRecording.callId);
    expect(useCallStore.getState().activeCalls[0]?.isRecording).toBe(false);
  });
});
