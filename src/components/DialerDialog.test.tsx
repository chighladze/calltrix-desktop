import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DialerDialog } from "./DialerDialog";

class FocusNode {
  isConnected = true;
  tabIndex = 0;
  hidden = false;
  disabled = false;
  dataset: { dialogInitialFocus?: string } = {};
  visible = true;
  focus = vi.fn(() => { documentMock.activeElement = this; });
  closest() { return this.hidden ? this : null; }
  matches() { return this.disabled; }
  getClientRects() { return this.visible ? [{}] : []; }
}
const handlers = new Map<string, (event: KeyboardEvent) => void>();
const documentMock = {
  activeElement: null as FocusNode | null,
  addEventListener: vi.fn((name: string, handler: (event: KeyboardEvent) => void) => handlers.set(name, handler)),
  removeEventListener: vi.fn((name: string) => handlers.delete(name)),
};
let renderer: ReactTestRenderer | undefined;
beforeEach(() => {
  vi.clearAllMocks();
  handlers.clear();
  vi.stubGlobal("document", documentMock);
  vi.stubGlobal("HTMLElement", FocusNode);
});
afterEach(() => {
  act(() => renderer?.unmount());
  renderer = undefined;
  vi.unstubAllGlobals();
});
function mount(controls: FocusNode[] = [new FocusNode(), new FocusNode()], role: "dialog" | "alertdialog" = "dialog") {
  const previous = new FocusNode();
  const fallback = new FocusNode();
  const dialog = Object.assign(new FocusNode(), { querySelectorAll: vi.fn(() => controls) });
  const close = vi.fn();
  documentMock.activeElement = previous;
  const render = (onClose = close) => <DialerDialog title="Audio levels" role={role} descriptionId="dialog-description" onClose={onClose} returnFocusRef={{ current: fallback as unknown as HTMLElement }}>
    <p id="dialog-description">Review the current action.</p>
    <button type="button">Test microphone</button>
  </DialerDialog>;
  act(() => {
    renderer = create(render(), {
      createNodeMock: element => element.props.role === role ? dialog : null,
    });
  });
  return { previous, fallback, dialog, controls, close, render };
}
function press(key: string, shiftKey = false) {
  const event = { key, shiftKey, preventDefault: vi.fn(), stopPropagation: vi.fn() };
  act(() => handlers.get("keydown")?.(event as unknown as KeyboardEvent));
  return event;
}

describe("compact dialer dialog", () => {
  it("names the modal and initially focuses its first enabled visible control", () => {
    const hidden = new FocusNode(); hidden.hidden = true;
    const disabled = new FocusNode(); disabled.disabled = true;
    const negativeTabIndex = new FocusNode(); negativeTabIndex.tabIndex = -1;
    const invisible = new FocusNode(); invisible.visible = false;
    const first = new FocusNode();
    mount([hidden, disabled, negativeTabIndex, invisible, first]);
    const modal = renderer!.root.find(node => node.type === "div" && node.props.role === "dialog");
    expect(modal.props["aria-modal"]).toBe("true");
    expect(renderer!.root.findByProps({ id: modal.props["aria-labelledby"] }).children).toEqual(["Audio levels"]);
    expect(first.focus).toHaveBeenCalledOnce();
    expect(hidden.focus).not.toHaveBeenCalled();
    expect(disabled.focus).not.toHaveBeenCalled();
    expect(negativeTabIndex.focus).not.toHaveBeenCalled();
    expect(invisible.focus).not.toHaveBeenCalled();
  });

  it("contains forward and reverse Tab at the boundaries without changing ordinary traversal", () => {
    const { controls } = mount([new FocusNode(), new FocusNode(), new FocusNode()]);
    expect(press("Tab", true).preventDefault).toHaveBeenCalledOnce();
    expect(documentMock.activeElement).toBe(controls[2]);
    expect(press("Tab").preventDefault).toHaveBeenCalledOnce();
    expect(documentMock.activeElement).toBe(controls[0]);
    documentMock.activeElement = controls[1];
    expect(press("Tab").preventDefault).not.toHaveBeenCalled();
    documentMock.activeElement = new FocusNode();
    expect(press("Tab").preventDefault).toHaveBeenCalledOnce();
    expect(documentMock.activeElement).toBe(controls[0]);
  });

  it("prefers an explicitly selected eligible control over the first header control", () => {
    const close = new FocusNode();
    const hiddenSelected = new FocusNode(); hiddenSelected.hidden = true; hiddenSelected.dataset.dialogInitialFocus = "true";
    const disabledSelected = new FocusNode(); disabledSelected.disabled = true; disabledSelected.dataset.dialogInitialFocus = "true";
    const selected = new FocusNode(); selected.dataset.dialogInitialFocus = "true";
    mount([close, hiddenSelected, disabledSelected, selected]);
    expect(selected.focus).toHaveBeenCalledOnce();
    expect(close.focus).not.toHaveBeenCalled();
    expect(hiddenSelected.focus).not.toHaveBeenCalled();
    expect(disabledSelected.focus).not.toHaveBeenCalled();
  });

  it("falls back to the first eligible control when a marked control is unavailable", () => {
    const first = new FocusNode();
    const selected = new FocusNode(); selected.disabled = true; selected.dataset.dialogInitialFocus = "true";
    mount([first, selected]);
    expect(first.focus).toHaveBeenCalledOnce();
    expect(selected.focus).not.toHaveBeenCalled();
  });

  it("focuses the dialog when no controls remain eligible", () => {
    const { dialog } = mount([]);
    expect(dialog.focus).toHaveBeenCalledOnce();
    expect(press("Tab").preventDefault).toHaveBeenCalledOnce();
    expect(dialog.focus).toHaveBeenCalledTimes(2);
  });

  it("uses the latest Escape callback without reinstalling listeners or resetting focus", () => {
    const { close, render, controls } = mount();
    const latestClose = vi.fn();
    act(() => renderer!.update(render(latestClose)));
    const event = press("Escape");
    expect(latestClose).toHaveBeenCalledOnce();
    expect(close).not.toHaveBeenCalled();
    expect(event.preventDefault).toHaveBeenCalledOnce();
    expect(event.stopPropagation).toHaveBeenCalledOnce();
    expect(documentMock.addEventListener).toHaveBeenCalledTimes(1);
    expect(controls[0].focus).toHaveBeenCalledOnce();
  });

  it("restores the connected opener and removes its listener on unmount", () => {
    const { previous, fallback } = mount();
    act(() => renderer!.unmount()); renderer = undefined;
    expect(previous.focus).toHaveBeenCalledOnce();
    expect(fallback.focus).not.toHaveBeenCalled();
    expect(handlers.size).toBe(0);
  });

  it("uses a connected fallback instead of a removed opener", () => {
    const { previous, fallback } = mount();
    previous.isConnected = false;
    act(() => renderer!.unmount()); renderer = undefined;
    expect(previous.focus).not.toHaveBeenCalled();
    expect(fallback.focus).toHaveBeenCalledOnce();
  });

  it("never focuses an opener or fallback removed by navigation", () => {
    const { previous, fallback } = mount();
    previous.isConnected = false; fallback.isConnected = false;
    act(() => renderer!.unmount()); renderer = undefined;
    expect(previous.focus).not.toHaveBeenCalled();
    expect(fallback.focus).not.toHaveBeenCalled();
  });

  it("gives alert dialogs the same description, keyboard trap, Escape and focus return", () => {
    const { controls, close, previous } = mount([new FocusNode(), new FocusNode()], "alertdialog");
    const modal = renderer!.root.find(node => node.type === "div" && node.props.role === "alertdialog");
    expect(modal.props["aria-describedby"]).toBe("dialog-description");
    expect(documentMock.activeElement).toBe(controls[0]);
    press("Tab", true);
    expect(documentMock.activeElement).toBe(controls[1]);
    press("Escape");
    expect(close).toHaveBeenCalledOnce();
    act(() => renderer!.unmount()); renderer = undefined;
    expect(previous.focus).toHaveBeenCalledOnce();
  });
});
