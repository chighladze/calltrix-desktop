import { createElement } from "react";
import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, describe, expect, it, vi } from "vitest";
import { callApi } from "../utils/api";
import { TransferDialog } from "./TransferDialog";

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("TransferDialog progress", () => {
  it("keeps a long blind transfer pending until the backend reports its result", () => {
    vi.useFakeTimers();
    vi.stubGlobal("HTMLElement", class {});
    vi.stubGlobal("document", { activeElement: null });
    vi.stubGlobal("window", { setTimeout, clearTimeout });
    const transfer = vi.spyOn(callApi, "transfer").mockReturnValue(new Promise(() => undefined));
    const onClose = vi.fn();
    let renderer!: ReactTestRenderer;

    act(() => {
      renderer = create(createElement(TransferDialog, { callId: 1001, onClose }));
    });
    act(() => {
      renderer.root.findByProps({ placeholder: "Enter number" }).props.onChange({
        target: { value: "2002" },
      });
    });
    act(() => {
      const buttons = renderer.root.findAllByType("button");
      buttons[buttons.length - 1].props.onClick();
    });

    expect(transfer).toHaveBeenCalledWith({ callId: 1001, targetNumber: "2002", attended: false });
    expect(JSON.stringify(renderer.toJSON())).toContain("Sending transfer request…");
    expect(onClose).not.toHaveBeenCalled();

    act(() => {
      const buttons = renderer.root.findAllByType("button");
      buttons[buttons.length - 1].props.onClick();
    });
    expect(transfer).toHaveBeenCalledTimes(1);

    act(() => {
      vi.advanceTimersByTime(1500);
    });
    expect(JSON.stringify(renderer.toJSON())).toContain("Waiting for transfer result…");
    expect(onClose).not.toHaveBeenCalled();

    act(() => renderer.unmount());
  });

  it("shows a neutral failure and keeps the target available for retry", async () => {
    vi.stubGlobal("HTMLElement", class {});
    vi.stubGlobal("document", { activeElement: null });
    vi.stubGlobal("window", { setTimeout, clearTimeout });
    const transfer = vi.spyOn(callApi, "transfer")
      .mockRejectedValueOnce(new Error("private SIP detail"))
      .mockResolvedValueOnce(undefined);
    const onClose = vi.fn();
    let renderer!: ReactTestRenderer;
    act(() => {
      renderer = create(createElement(TransferDialog, { callId: 1001, onClose }));
    });
    act(() => {
      renderer.root.findByProps({ placeholder: "Enter number" }).props.onChange({
        target: { value: "2002" },
      });
    });

    await act(async () => {
      const buttons = renderer.root.findAllByType("button");
      buttons[buttons.length - 1].props.onClick();
    });
    expect(JSON.stringify(renderer.toJSON())).toContain("Could not transfer the call. Check the number and try again.");
    expect(JSON.stringify(renderer.toJSON())).not.toContain("private SIP detail");
    expect(renderer.root.findByProps({ placeholder: "Enter number" }).props.value).toBe("2002");
    expect(onClose).not.toHaveBeenCalled();

    await act(async () => {
      const buttons = renderer.root.findAllByType("button");
      buttons[buttons.length - 1].props.onClick();
    });
    expect(transfer).toHaveBeenCalledTimes(2);
    expect(onClose).toHaveBeenCalledOnce();
    act(() => renderer.unmount());
  });
});
