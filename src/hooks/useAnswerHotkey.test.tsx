import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IncomingCallWindow } from "../pages/IncomingCallWindow";
import { useAppStore } from "../store/appStore";
import { callApi, settingsApi } from "../utils/api";
import * as incomingAnswer from "../utils/incomingCallAnswer";

let renderer: ReactTestRenderer;

beforeEach(() => {
  vi.stubGlobal("window", Object.assign(new EventTarget(), {
    location: { hash: "#/incoming-call?callId=77" },
  }));
  vi.stubGlobal("BroadcastChannel", undefined);
  useAppStore.setState({ settings: null });
  vi.spyOn(callApi, "getIncomingCallDetails").mockReturnValue(new Promise(() => {}));
  vi.spyOn(incomingAnswer, "answerIncomingCall").mockResolvedValue("handledElsewhere");
});

afterEach(() => {
  act(() => renderer?.unmount());
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function mountPopup(hotkey: Promise<string>) {
  vi.spyOn(settingsApi, "getAnswerHotkey").mockReturnValue(hotkey);
  await act(async () => { renderer = create(<IncomingCallWindow />); });
}

async function press(key: string) {
  const event = Object.assign(new Event("keydown", { cancelable: true }), { key });
  await act(async () => { window.dispatchEvent(event); });
  return event.defaultPrevented;
}

describe("incoming popup answer shortcut", () => {
  it("ignores all shortcuts while loading and then only accepts the configured F9", async () => {
    let resolve!: (key: string) => void;
    await mountPopup(new Promise<string>(done => { resolve = done; }));
    expect(await press("F2")).toBe(false);
    expect(await press("F9")).toBe(false);
    expect(renderer.root.findByProps({ "aria-label": "Answer" }).props.disabled).toBe(false);
    await act(async () => { resolve("F9"); });
    expect(await press("F2")).toBe(false);
    expect(incomingAnswer.answerIncomingCall).not.toHaveBeenCalled();
    expect(await press("F9")).toBe(true);
    expect(incomingAnswer.answerIncomingCall).toHaveBeenCalledExactlyOnceWith(77, "hotkey");
  });

  it("keeps manual answer available after a failed read without exposing the error", async () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    await mountPopup(Promise.reject("private.example.invalid"));
    expect(await press("F2")).toBe(false);
    expect(await press("F9")).toBe(false);
    expect(incomingAnswer.answerIncomingCall).not.toHaveBeenCalled();
    expect(JSON.stringify(log.mock.calls)).not.toContain("private.example.invalid");
    expect(renderer.root.findAllByProps({ role: "alert" })).toHaveLength(0);
    const answer = renderer.root.findByProps({ "aria-label": "Answer" });
    expect(answer.props.disabled).toBe(false);
    await act(async () => { answer.props.onClick(); });
    expect(incomingAnswer.answerIncomingCall).toHaveBeenCalledExactlyOnceWith(77, undefined);
  });

  it("never substitutes F2 for an invalid setting", async () => {
    await mountPopup(Promise.resolve("F13"));
    expect(await press("F2")).toBe(false);
    expect(incomingAnswer.answerIncomingCall).not.toHaveBeenCalled();
  });

  it("accepts F2 once it has been explicitly loaded", async () => {
    await mountPopup(Promise.resolve("F2"));
    expect(await press("F2")).toBe(true);
    expect(incomingAnswer.answerIncomingCall).toHaveBeenCalledExactlyOnceWith(77, "hotkey");
  });
});
