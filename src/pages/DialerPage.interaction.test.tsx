import { act, create, type ReactTestInstance, type ReactTestRenderer } from "react-test-renderer";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import accountFixture from "../../tests/contract/account.json";
import activeCallFixture from "../../tests/contract/active_call.json";
import type { Account, ActiveCall, AppSettings, CallRecord, RegistrationStatus } from "../types";
import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import { useCallStore } from "../store/callStore";
import { accountApi, callApi, settingsApi } from "../utils/api";
import { playDtmfClick } from "../utils/callSounds";
import { publishIncomingCallActionUpdate } from "../utils/incomingCallActionChannel";
import { DialerPage } from "./DialerPage";

vi.mock("../utils/callSounds", () => ({ playDtmfClick: vi.fn() }));
const account: Account = { ...accountFixture, transport: "udp", srtp: "disabled", registrationStatus: "registered" };
const settings = {
  selectedAccountId: account.id, enableSounds: true, localDtmf: true, doNotDisturb: false,
  volumeOutput: 0.5, volumeInput: 0.7, micAmplification: false, dtmfMethod: "auto",
} as AppSettings;
function history(number: string): CallRecord[] {
  return [{ id: "history-1", remoteName: "", remoteNumber: number, callType: "outgoing", startedAt: "2026-01-01T10:00:00Z", durationSecs: 10, accountId: account.id }];
}
function active(number: string): ActiveCall {
  return { ...activeCallFixture, callId: 42, remoteNumber: number, direction: "outgoing",
    state: "connected", isRecording: false, mediaSecurity: "udpRtp", isEncrypted: false };
}
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
let renderer: ReactTestRenderer | undefined;
const focus = vi.fn();
beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  const storage = new Map<string, string>();
  const localStorage = { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value), removeItem: (key: string) => storage.delete(key) };
  vi.stubGlobal("window", Object.assign(new EventTarget(), { localStorage, setInterval, clearInterval, requestAnimationFrame: vi.fn(() => 1), cancelAnimationFrame: vi.fn() }));
  vi.stubGlobal("document", Object.assign(new EventTarget(), { activeElement: null }));
  vi.stubGlobal("HTMLElement", class {});
  vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  vi.stubGlobal("BroadcastChannel", undefined);
  useCallStore.setState(useCallStore.getInitialState(), true);
  useAccountStore.setState({ accounts: [account], selectedAccountId: account.id, registrationStatuses: { [account.id]: "registered" } });
  useAppStore.setState({ settings: { ...settings }, videoAvailable: false });
  vi.spyOn(accountApi, "getAll").mockResolvedValue([account]);
  vi.spyOn(accountApi, "unregister").mockResolvedValue();
  vi.spyOn(accountApi, "register").mockResolvedValue();
  vi.spyOn(settingsApi, "get").mockResolvedValue({ ...settings });
  vi.spyOn(settingsApi, "patch").mockImplementation(async patch => ({ ...useAppStore.getState().settings!, ...patch }));
  vi.spyOn(callApi, "getHistory").mockResolvedValue(history("2002"));
  vi.spyOn(callApi, "make").mockResolvedValue(42);
  vi.spyOn(callApi, "getQualityDiagnostics").mockResolvedValue([]);
  vi.spyOn(callApi, "startMicMonitor").mockResolvedValue();
  vi.spyOn(callApi, "stopMicMonitor").mockResolvedValue();
  vi.spyOn(callApi, "getMicLevel").mockResolvedValue(0);
  vi.spyOn(callApi, "getSpeakerLevel").mockResolvedValue(0);
  vi.spyOn(callApi, "startMicLoopback").mockResolvedValue();
  vi.spyOn(callApi, "stopMicLoopback").mockResolvedValue();
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});
afterEach(async () => {
  await act(async () => renderer?.unmount());
  renderer = undefined;
  vi.clearAllTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
async function mount() {
  await act(async () => { renderer = create(<MemoryRouter><DialerPage /></MemoryRouter>, {
    createNodeMock: element => element.type === "canvas" ? null : Object.assign(new EventTarget(), { focus, isConnected: true, querySelectorAll: () => [], setSelectionRange: vi.fn(), value: "" }),
  }); });
}
function button(label: string) { return renderer!.root.findAll(node => node.type === "button" && node.props["aria-label"] === label)[0]; }
function text(node: ReactTestInstance): string { return node.children.map(child => typeof child === "string" ? child : text(child)).join(""); }
async function click(label: string) { await act(async () => button(label).props.onClick()); }
function edit(number: string) {
  act(() => renderer!.root.findByProps({ "aria-label": "Phone number" }).props.onChange({ currentTarget: { value: number, selectionStart: number.length, selectionEnd: number.length } }));
}

describe("compact Dialer workflow", () => {
  it.each([
    ["missing", "unregistered", undefined, "Add or select"],
    ["disabled", "registered", { ...account, enabled: false }, "disabled"],
    ["unsupported", "registered", { ...account, transport: "tcp", srtp: "required" }, "unsupported"],
    ["offline", "unregistered", account, "offline"],
    ["connecting", "registering", account, "Connecting"],
    ["disconnecting", "unregistering", account, "Disconnecting"],
    ["unconfirmed", "unregisterFailed", account, "unconfirmed"],
    ["registration error", { error: { message: "Sensitive server response" } }, account, "Registration failed"],
  ] as const)("prevents calls for %s readiness without auto-registering", async (_name, status, selected, message) => {
    useAccountStore.setState({ accounts: selected ? [selected as Account] : [], selectedAccountId: selected?.id ?? null, registrationStatuses: { [account.id]: status as RegistrationStatus } });
    vi.mocked(accountApi.getAll).mockResolvedValue(selected ? [selected as Account] : []);
    await mount(); edit("2002");
    expect(button("Call").props.disabled).toBe(true);
    await click("Call");
    expect(text(renderer!.root)).not.toContain(message);
    expect(button("Call").props.title).toContain(message);
    expect(button("Call").props.title).not.toContain("Sensitive server response");
    expect(text(renderer!.root)).not.toContain("Sensitive server response");
    expect(callApi.make).not.toHaveBeenCalled(); expect(accountApi.register).not.toHaveBeenCalled();
  });

  it("keeps idle capture off, edits digits with configured local tones and clears inside the field", async () => {
    await mount();
    expect(callApi.startMicMonitor).not.toHaveBeenCalled();
    await click("Dial 2");
    expect(useCallStore.getState().dialInput).toBe("2");
    expect(playDtmfClick).toHaveBeenCalledWith("2");
    act(() => useAppStore.setState({ settings: { ...settings, localDtmf: false } }));
    await click("Dial 3");
    expect(playDtmfClick).toHaveBeenCalledOnce();
    expect(button("Delete last digit")).toBeDefined();
    await click("Clear number");
    expect(useCallStore.getState().dialInput).toBe("");
    expect(focus).toHaveBeenCalled();
    expect(text(button("Call"))).toBe("Call");
  });

  it.each(["input", "keypad"])("uses the shared outgoing coordinator for Enter on the %s", async target => {
    await mount(); edit("2002");
    const node = target === "input" ? renderer!.root.findByProps({ "aria-label": "Phone number" }) : button("Dial 2");
    const event = { key: "Enter", repeat: false, nativeEvent: { isComposing: false }, preventDefault: vi.fn() };
    await act(async () => { node.props.onKeyDown(event); node.props.onKeyDown(event); });
    expect(callApi.make).toHaveBeenCalledOnce();
    expect(callApi.make).toHaveBeenCalledWith("2002", account.id, false);
    expect(accountApi.register).not.toHaveBeenCalled();
    expect(text(button("Hang up"))).toContain("End");
  });

  it("mounts account options only while open and marks the selected option for initial focus", async () => {
    await mount();
    expect(text(renderer!.root)).not.toContain("Online · Ready to call");
    expect(button("Select SIP account").props.className).toContain("max-w-[220px]");
    expect(button("Select SIP account").props.className).toContain("rounded-full");
    expect(button("Add SIP account").props.className).toContain("rounded-full");
    expect(renderer!.root.findAllByProps({ role: "dialog" })).toHaveLength(0);
    await click("Select SIP account");
    expect(renderer!.root.findByProps({ role: "dialog" }).props["aria-modal"]).toBe("true");
    const selected = renderer!.root.findByProps({ "data-dialog-initial-focus": "true" });
    expect(selected.props["aria-pressed"]).toBe(true);
    expect(text(selected)).toContain("Online · Ready to call");
    await act(async () => selected.props.onClick());
    expect(renderer!.root.findAllByProps({ role: "dialog" })).toHaveLength(0);
    expect(text(renderer!.root)).not.toContain("Online · Ready to call");
  });

  it("blocks Call while the previous account is awaiting confirmed Offline", async () => {
    const nextAccount = { ...account, id: "account-b", label: "Second account" };
    const pending = deferred<void>();
    useAccountStore.setState({
      accounts: [account, nextAccount],
      registrationStatuses: { [account.id]: "registered", [nextAccount.id]: "registered" },
      switchingAccountIds: [],
    });
    vi.mocked(accountApi.getAll).mockResolvedValue([account, nextAccount]);
    vi.mocked(accountApi.unregister).mockReturnValue(pending.promise);
    await mount(); edit("2002");
    await click("Select SIP account");
    const option = renderer!.root.findAll(node => node.type === "button" && text(node).includes("Second account"))[0];
    await act(async () => option.props.onClick());
    expect(accountApi.unregister).toHaveBeenCalledWith(account.id);
    expect(useAccountStore.getState().getStatus(account.id)).toBe("unregistering");
    expect(button("Call").props.disabled).toBe(true);
    expect(text(renderer!.root)).not.toContain("Finishing account switch");
    expect(button("Call").props.title).toContain("Finishing account switch");
    expect(callApi.make).not.toHaveBeenCalled();

    await act(async () => { pending.resolve(); await pending.promise; await Promise.resolve(); });
    expect(useAccountStore.getState().switchingAccountIds).toEqual([]);
    expect(button("Call").props.disabled).toBe(false);
  });

  it("preserves newer selection, account data and settings when an older load resolves", async () => {
    const accounts = deferred<Account[]>(); const saved = deferred<AppSettings>();
    vi.mocked(accountApi.getAll).mockReturnValueOnce(accounts.promise);
    vi.mocked(settingsApi.get).mockReturnValueOnce(saved.promise);
    await mount();
    const newer = { ...account, id: "new-account", label: "New account" };
    act(() => {
      useAccountStore.setState({ accounts: [newer], selectedAccountId: newer.id });
      useAppStore.setState({ settings: { ...settings, volumeOutput: 0.9 } });
    });
    await act(async () => { accounts.resolve([account]); saved.resolve(settings); });
    expect(useAccountStore.getState().accounts).toEqual([newer]);
    expect(useAccountStore.getState().selectedAccountId).toBe(newer.id);
    expect(useAppStore.getState().settings?.volumeOutput).toBe(0.9);
  });

  it("shows loading before an empty-account result and uses newer saved selection when choosing an account", async () => {
    const pending = deferred<Account[]>();
    const newer = { ...account, id: "new-account", label: "New account" };
    useAccountStore.setState({ accounts: [], selectedAccountId: null });
    vi.mocked(accountApi.getAll).mockReturnValueOnce(pending.promise);
    await mount();
    expect(button("Loading SIP accounts").props.disabled).toBe(true);
    expect(button("Add SIP account")).toBeUndefined();
    act(() => useAppStore.setState({ settings: { ...settings, selectedAccountId: newer.id } }));
    await act(async () => pending.resolve([account, newer]));
    expect(useAccountStore.getState().selectedAccountId).toBe(newer.id);
    expect(accountApi.register).not.toHaveBeenCalled();
  });

  it("ignores account responses after unmount and exposes retry after load failure", async () => {
    vi.mocked(accountApi.getAll).mockRejectedValueOnce(new Error("private storage failure"));
    await mount();
    expect(text(renderer!.root)).toContain("Dialer data could not be refreshed.");
    await click("Retry loading accounts");
    expect(button("Retry loading accounts")).toBeUndefined();
    const pending = deferred<Account[]>();
    vi.mocked(accountApi.getAll).mockReturnValueOnce(pending.promise);
    await act(async () => renderer!.unmount()); renderer = undefined;
    await mount(); await act(async () => renderer!.unmount()); renderer = undefined;
    const newer = { ...account, label: "Updated elsewhere" };
    useAccountStore.setState({ accounts: [newer] });
    await act(async () => pending.resolve([account]));
    expect(useAccountStore.getState().accounts).toEqual([newer]);
  });

  it("reports a settings load failure accurately and retries the combined Dialer load", async () => {
    vi.mocked(settingsApi.get).mockRejectedValueOnce(new Error("private settings detail"));
    await mount();
    expect(text(renderer!.root)).toContain("Dialer data could not be refreshed.");
    expect(text(renderer!.root)).not.toContain("private settings detail");
    await click("Retry loading accounts");
    expect(button("Retry loading accounts")).toBeUndefined();
    expect(settingsApi.get).toHaveBeenCalledTimes(2);
  });

  it.each([
    ["Transfer", "Close transfer"],
    ["DTMF", "Close DTMF Tones"],
    ["Audio levels", "Close Audio Levels"],
    ["quality", "Close quality diagnostics"],
  ])("anchors the %s dialog outside scrolled active-call content", async (openLabel, closeLabel) => {
    await mount();
    act(() => useCallStore.getState().addActiveCall({ ...active("3003"), remoteName: "Long caller name ".repeat(30) }));
    const scrollContent = renderer!.root.findAll(node => node.type === "div" && typeof node.props.className === "string" && node.props.className.includes("active-call-view"))[0];
    scrollContent.instance.scrollTop = 320;
    const opener = openLabel === "quality"
      ? renderer!.root.findAll(node => node.type === "button" && node.props["aria-label"]?.startsWith("RTP quality and jitter:"))[0]
      : button(openLabel);
    await act(async () => opener.props.onClick());
    const dialog = renderer!.root.findByProps({ role: "dialog" });
    let ancestor: ReactTestInstance | null = dialog.parent;
    while (ancestor) {
      expect(ancestor).not.toBe(scrollContent);
      ancestor = ancestor.parent;
    }
    expect(button(closeLabel)).toBeDefined();
    await click(closeLabel);
    expect(renderer!.root.findAllByProps({ role: "dialog" })).toHaveLength(0);
  });

  it("keeps the latest live outgoing call for Redial over delayed history", async () => {
    const pending = deferred<CallRecord[]>();
    vi.mocked(callApi.getHistory).mockReturnValueOnce(pending.promise);
    await mount();
    expect(button("Redial").props["aria-busy"]).toBe(true);
    expect(text(button("Redial"))).toBe("Loading…");
    act(() => useCallStore.getState().addActiveCall(active("3003")));
    act(() => useCallStore.getState().removeActiveCall(42));
    await act(async () => pending.resolve(history("2002")));
    await click("Redial");
    expect(useCallStore.getState().dialInput).toBe("3003");
    expect(callApi.make).not.toHaveBeenCalled();
  });

  it("leaves failed answers to the popup and keeps the dialer blocked while confirmation is pending", async () => {
    await mount();
    edit("2002");
    expect(button("Call").props.disabled).toBe(false);
    act(() => useCallStore.getState().addActiveCall({ ...active("3003"), direction: "incoming", state: "ringing" }));
    act(() => {
      useCallStore.setState({ answerUnconfirmedCallIds: [42] });
      publishIncomingCallActionUpdate({ callId: 42, action: "answer", phase: "failed", message: "Could not answer the incoming call." });
    });
    expect(button("Answer incoming call")).toBeUndefined();
    expect(button("Call").props.disabled).toBe(true);
    expect(renderer!.root.findAllByProps({ role: "alertdialog" })).toHaveLength(0);
    await click("Call");
    const event = Object.assign(new Event("keydown", { cancelable: true }), { key: "Escape" });
    act(() => { document.dispatchEvent(event); });
    expect(event.defaultPrevented).toBe(false);
    expect(renderer!.root.findAllByProps({ role: "alertdialog" })).toHaveLength(0);
    expect(useCallStore.getState().answerUnconfirmedCallIds).toEqual([42]);
    expect(callApi.make).not.toHaveBeenCalled();
    expect(useCallStore.getState().dialInput).toBe("2002");
  });

  it("retries failed Redial history and keeps Contact bound to the current input", async () => {
    vi.mocked(callApi.getHistory).mockRejectedValueOnce(new Error("private history failure"));
    await mount(); expect(button("Redial").props.disabled).toBe(true);
    await click("Retry redial history"); await click("Redial");
    await click("Add contact");
    expect(renderer!.root.findAllByType("input").some(node => node.props.value === "2002")).toBe(true);
  });

  it("keeps speaker and microphone volume sliders beside the call controls without idle capture", async () => {
    await mount();
    const controls = renderer!.root.findByProps({ "aria-label": "Call controls" });
    const sliders = controls.findAll(node => node.type === "input" && node.props.type === "range");
    expect(sliders.map(slider => slider.props["aria-label"])).toEqual(["Speaker volume", "Microphone volume"]);
    expect(sliders.map(slider => slider.props["aria-orientation"])).toEqual(["vertical", "vertical"]);
    expect(sliders.map(slider => slider.props.value)).toEqual([50, 70]);
    expect(sliders[1].props["aria-valuetext"]).toContain("recommended");
    expect(callApi.startMicMonitor).not.toHaveBeenCalled();

    act(() => sliders[0].props.onChange({ target: { value: "80" } }));
    await act(async () => { await vi.advanceTimersByTimeAsync(350); });
    expect(settingsApi.patch).toHaveBeenCalledWith({ volumeOutput: 0.8 });
    expect(controls.findAll(node => node.type === "input" && node.props["aria-label"] === "Speaker volume")[0].props.value).toBe(80);
    expect(callApi.startMicMonitor).not.toHaveBeenCalled();
  });

  it("keeps microphone gain guidance on the Audio Levels slider", async () => {
    await mount();
    await click("Audio levels");
    const microphone = renderer!.root.findByProps({ role: "dialog" })
      .findAll(node => node.type === "input" && node.props["aria-label"] === "Microphone volume")[0];
    expect(microphone.props["aria-valuetext"]).toBe("70 percent, recommended");
  });

  it("restores a failed inline microphone volume change and shows an error without opening Audio", async () => {
    vi.mocked(settingsApi.patch).mockRejectedValueOnce(new Error("private settings detail"));
    await mount();
    const microphone = renderer!.root.findByProps({ "aria-label": "Call controls" })
      .findAll(node => node.type === "input" && node.props["aria-label"] === "Microphone volume")[0];
    act(() => microphone.props.onChange({ target: { value: "90" } }));
    await act(async () => { await vi.advanceTimersByTimeAsync(350); });
    expect(renderer!.root.findByProps({ "aria-label": "Call controls" })
      .findAll(node => node.type === "input" && node.props["aria-label"] === "Microphone volume")[0].props.value).toBe(70);
    expect(text(renderer!.root)).toContain("Audio levels were not saved. Previous values restored.");
    expect(text(renderer!.root)).not.toContain("private settings detail");
    expect(callApi.startMicMonitor).not.toHaveBeenCalled();
  });

  it("clears a previous save error while an inline volume retry is pending", async () => {
    const retry = deferred<AppSettings>();
    vi.mocked(settingsApi.patch).mockRejectedValueOnce(new Error("private settings detail")).mockReturnValueOnce(retry.promise);
    await mount();
    const microphone = () => renderer!.root.findByProps({ "aria-label": "Call controls" })
      .findAll(node => node.type === "input" && node.props["aria-label"] === "Microphone volume")[0];
    act(() => microphone().props.onChange({ target: { value: "90" } }));
    await act(async () => { await vi.advanceTimersByTimeAsync(350); });
    expect(text(renderer!.root)).toContain("Previous values restored.");

    act(() => microphone().props.onChange({ target: { value: "60" } }));
    expect(microphone().props.value).toBe(60);
    expect(text(renderer!.root)).not.toContain("Previous values restored.");
    await act(async () => { await vi.advanceTimersByTimeAsync(350); });
    expect(text(renderer!.root)).not.toContain("Previous values restored.");
    await act(async () => retry.resolve({ ...settings, volumeInput: 0.6 }));
    expect(microphone().props.value).toBe(60);
  });

  it("saves DND once, retains the confirmed state while busy and merges only its own field", async () => {
    const pending = deferred<AppSettings>(); vi.mocked(settingsApi.patch).mockReturnValueOnce(pending.promise);
    await mount();
    const dnd = button("Do Not Disturb");
    await act(async () => { dnd.props.onClick(); dnd.props.onClick(); });
    expect(settingsApi.patch).toHaveBeenCalledOnce();
    expect(settingsApi.patch).toHaveBeenCalledWith({ doNotDisturb: true });
    expect(button("Do Not Disturb").props["aria-pressed"]).toBe(false);
    expect(button("Do Not Disturb").props["aria-busy"]).toBe(true);
    act(() => useAppStore.setState({ settings: { ...settings, volumeOutput: 0.8 } }));
    await act(async () => pending.resolve({ ...settings, doNotDisturb: true }));
    expect(useAppStore.getState().settings).toMatchObject({ doNotDisturb: true, volumeOutput: 0.8 });
  });

  it("retains confirmed DND and audio levels on persistence failure with accessible errors", async () => {
    vi.mocked(settingsApi.patch).mockRejectedValue(new Error("private persistence detail"));
    await mount(); await click("Do Not Disturb");
    expect(button("Do Not Disturb").props["aria-pressed"]).toBe(false);
    expect(text(renderer!.root)).toContain("Do Not Disturb was not saved.");
    await click("Audio levels");
    expect(callApi.startMicMonitor).toHaveBeenCalled();
    const speaker = renderer!.root.findAll(node => node.type === "input" && node.props["aria-label"] === "Speaker volume")[0];
    act(() => speaker.props.onChange({ target: { value: "80" } }));
    await act(async () => { await vi.advanceTimersByTimeAsync(350); });
    expect(renderer!.root.findAll(node => node.type === "input" && node.props["aria-label"] === "Speaker volume")[0].props.value).toBe(50);
    expect(text(renderer!.root)).toContain("Audio levels were not saved.");
    expect(text(renderer!.root)).not.toContain("private persistence detail");
  });

  it("serializes the explicit microphone test and stops a late start after the dialog closes", async () => {
    const pending = deferred<void>(); vi.mocked(callApi.startMicLoopback).mockReturnValueOnce(pending.promise);
    await mount(); await click("Audio levels");
    const test = button("Test microphone");
    await act(async () => { test.props.onClick(); test.props.onClick(); });
    expect(callApi.startMicLoopback).toHaveBeenCalledOnce();
    expect(button("Test microphone").props["aria-busy"]).toBe(true);
    await click("Close Audio Levels");
    expect(callApi.stopMicLoopback).toHaveBeenCalledOnce();
    await act(async () => pending.resolve());
    expect(callApi.stopMicLoopback).toHaveBeenCalledTimes(2);
  });
});
