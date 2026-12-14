import { createElement } from "react";
import { act, create, type ReactTestInstance, type ReactTestRenderer } from "react-test-renderer";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../store/appStore";
import type { AppSettings } from "../../types";
import { settingsApi } from "../../utils/api";
import { RecordingSettingsPage } from "./RecordingSettingsPage";

const dialogOpen = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: dialogOpen,
}));

const savedSettings = {
  recordingPath:
    "C:\\Synthetic\\Customer-Free\\Very\\Long\\Nested\\Recording\\Archive\\Recordings",
  recordingFormat: "mp3",
  autoRecording: true,
} as AppSettings;

function textContent(node: ReactTestInstance): string {
  return node.children
    .map((child) => (typeof child === "string" ? child : textContent(child)))
    .join("");
}

function findButton(renderer: ReactTestRenderer, label: string): ReactTestInstance {
  return renderer.root.find(
    (node) => node.type === "button" && textContent(node) === label,
  );
}

let renderer: ReactTestRenderer | undefined;

beforeEach(() => {
  dialogOpen.mockReset();
  useAppStore.setState({ settings: null });
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(settingsApi, "get").mockResolvedValue({ ...savedSettings });
  vi.spyOn(settingsApi, "patch").mockResolvedValue({ ...savedSettings });
});

afterEach(async () => {
  await act(async () => {
    renderer?.unmount();
  });
  renderer = undefined;
  vi.restoreAllMocks();
});

async function mountPage() {
  await act(async () => {
    renderer = create(
      createElement(
        MemoryRouter,
        null,
        createElement(RecordingSettingsPage),
      ),
    );
    await Promise.resolve();
    await Promise.resolve();
  });
}

async function flushAsyncWork() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("CT-03 local recording settings policy", () => {
  it("shows preserved values without exposing a recording mutation", async () => {
    await mountPage();

    const status = renderer!.root.findByProps({ role: "status" });
    expect(textContent(status)).toContain("does not capture calls");
    expect(textContent(status)).toContain("preserved");

    const path = renderer!.root.findByProps({
      "aria-label": "Saved recording location",
    });
    expect(path.props.value).toBe(savedSettings.recordingPath);
    expect(path.props.readOnly).toBe(true);
    expect(path.props.disabled).not.toBe(true);
    expect(path.props.onChange).toBeUndefined();

    const mp3 = renderer!.root.findByProps({
      "aria-label": "Saved recording format: MP3",
    });
    const wav = renderer!.root.findByProps({
      "aria-label": "Saved recording format: WAV",
    });
    expect(mp3.props.checked).toBe(true);
    expect(mp3.props.disabled).toBe(true);
    expect(wav.props.checked).toBe(false);
    expect(wav.props.disabled).toBe(true);

    const autoRecordingInputs = renderer!.root.findAll(
      (node) => node.type === "input" && node.props.type === "checkbox",
    );
    expect(autoRecordingInputs).toHaveLength(1);
    const autoRecording = autoRecordingInputs[0];
    expect(autoRecording.props.checked).toBe(true);
    expect(autoRecording.props.disabled).toBe(true);
    expect(
      renderer!.root.findAll((node) =>
        typeof node.type === "string" &&
        textContent(node).includes("Auto Recording: On") &&
        textContent(node).includes("inactive and preserved"),
      ).length,
    ).toBeGreaterThan(0);

    const browse = renderer!.root.findByProps({
      "aria-label": "Choose recording folder",
    });
    expect(browse.props.disabled).toBe(true);
    expect(browse.props.onClick).toBeUndefined();

    const save = findButton(renderer!, "Save");
    expect(save.props.disabled).toBe(true);
    await act(async () => {
      save.props.onClick();
      autoRecording.props.onChange({ target: { checked: false } });
    });

    expect(settingsApi.patch).not.toHaveBeenCalled();
    expect(dialogOpen).not.toHaveBeenCalled();
  });

  it("keeps the disabled policy visible and retries a failed settings load", async () => {
    const privateBackendDetail = "C:\\Private\\Customer\\recordings.json";
    vi.mocked(settingsApi.get)
      .mockRejectedValueOnce(new Error(privateBackendDetail))
      .mockResolvedValueOnce({ ...savedSettings });

    await mountPage();
    await flushAsyncWork();

    expect(textContent(renderer!.root.findByProps({ role: "status" }))).toContain(
      "does not capture calls",
    );
    const alert = renderer!.root.findByProps({ role: "alert" });
    expect(textContent(alert)).toContain(
      "Could not load saved recording preferences.",
    );
    expect(textContent(alert)).not.toContain(privateBackendDetail);
    expect(console.error).toHaveBeenCalledWith("Failed to load settings.");

    await act(async () => {
      findButton(renderer!, "Retry").props.onClick();
      await Promise.resolve();
      await Promise.resolve();
    });
    await flushAsyncWork();

    expect(settingsApi.get).toHaveBeenCalledTimes(2);
    expect(renderer!.root.findAllByProps({ role: "alert" })).toHaveLength(0);
    expect(
      renderer!.root.findByProps({ "aria-label": "Saved recording location" })
        .props.value,
    ).toBe(savedSettings.recordingPath);
  });
});
