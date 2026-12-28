import { useState, type ReactNode } from "react";
import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, describe, expect, it, vi } from "vitest";
import { IncomingCallsRegion } from "./IncomingCallsRegion";

// react-test-renderer has no DOM portal renderer. Keep the React subtree
// mounted and record the container that React DOM would render it into.
const portal = vi.hoisted(() => vi.fn<(node: ReactNode, host: unknown) => ReactNode>(node => node));
vi.mock("react-dom", () => ({ createPortal: portal }));

class ElementStub {
  parentElement: ElementStub | null = null;
  children: ElementStub[] = [];
  hidden = false;
  tabIndex = 0;
  disabled = false;
  isConnected = true;
  className = "";
  constructor(readonly ownerDocument: DocumentStub, readonly role = "") {}
  appendChild(child: ElementStub) {
    child.remove();
    child.parentElement = this;
    this.children.push(child);
  }
  remove() {
    if (this.parentElement) this.parentElement.children = this.parentElement.children.filter(child => child !== this);
    this.parentElement = null;
  }
  contains(element: ElementStub | null): boolean {
    return element === this || this.children.some(child => child.contains(element));
  }
  closest(selector: string): ElementStub | null {
    const matches = selector.includes("[hidden]") ? this.hidden : this.role === "dialog" || this.role === "alertdialog";
    return matches ? this : this.parentElement?.closest(selector) ?? null;
  }
  getClientRects() { return this.hidden ? [] : [{}]; }
  matches() { return this.disabled; }
  focus = vi.fn(() => { this.ownerDocument.activeElement = this; });
  querySelectorAll(): ElementStub[] {
    return this.children.flatMap(child => [...(child.role === "control" ? [child] : []), ...child.querySelectorAll()]);
  }
}

class DocumentStub {
  readonly body: ElementStub = new ElementStub(this);
  dialogs: ElementStub[] = [];
  activeElement: ElementStub | null = null;
  querySelectorAll = () => this.dialogs;
  createElement = () => new ElementStub(this);
  addEventListener = vi.fn();
  removeEventListener = vi.fn();
}

let renderer: ReactTestRenderer | undefined;
afterEach(() => {
  act(() => renderer?.unmount());
  renderer = undefined;
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

function prepare() {
  const doc = new DocumentStub();
  const anchor = new ElementStub(doc);
  doc.body.appendChild(anchor);
  let update = () => {};
  const observer = { observe: vi.fn(), disconnect: vi.fn() };
  vi.stubGlobal("document", doc);
  vi.stubGlobal("HTMLElement", ElementStub);
  vi.stubGlobal("MutationObserver", class {
    constructor(handler: () => void) { update = handler; }
    observe = observer.observe;
    disconnect = observer.disconnect;
  });
  function Draft() {
    const [target, setTarget] = useState("");
    return <input value={target} onChange={event => setTarget(event.target.value)} />;
  }
  const mount = () => {
    act(() => { renderer = create(<IncomingCallsRegion><Draft /></IncomingCallsRegion>,
      { createNodeMock: node => node.type === "div" ? anchor : null }); });
    return portal.mock.calls[0][1] as ElementStub;
  };
  return { doc, anchor, mount, update: () => act(() => update()), observer };
}

describe("incoming calls while editing a dialog", () => {
  it("moves the same controls into the opened dialog and back without touching the editor's focus or transfer draft", () => {
    const { doc, anchor, mount, update, observer } = prepare();
    const host = mount();
    expect(host.parentElement).toBe(anchor);
    expect(host.className).toContain("fixed");
    act(() => renderer!.root.findByType("input").props.onChange({ target: { value: "214" } }));

    const dialog = new ElementStub(doc, "dialog");
    const editor = new ElementStub(doc, "control");
    dialog.appendChild(editor);
    doc.activeElement = editor;
    doc.dialogs = [dialog];
    update();
    expect(dialog.contains(host)).toBe(true);
    expect(host.className).toBe("contents");
    expect(doc.activeElement).toBe(editor);
    expect(editor.focus).not.toHaveBeenCalled();
    expect(renderer!.root.findByType("input").props.value).toBe("214");
    doc.dialogs = [];
    update();
    expect(host.parentElement).toBe(anchor);
    expect(host.className).toContain("fixed");
    expect(renderer!.root.findByType("input").props.value).toBe("214");
    expect(portal.mock.calls.every(([, target]) => target === host)).toBe(true);
    act(() => renderer!.unmount());
    renderer = undefined;
    expect(host.parentElement).toBeNull();
    expect(observer.disconnect).toHaveBeenCalledOnce();
  });

  it("includes call controls in the active alert dialog and wraps keyboard focus at its boundary", () => {
    const { doc, mount } = prepare();
    const alert = new ElementStub(doc, "alertdialog");
    const cancel = new ElementStub(doc, "control");
    alert.appendChild(cancel);
    doc.activeElement = cancel;
    doc.dialogs = [alert, new ElementStub(doc, "dialog")];
    const host = mount();
    expect(alert.contains(host)).toBe(true);
    const answer = new ElementStub(doc, "control");
    const transfer = new ElementStub(doc, "control");
    host.appendChild(answer);
    host.appendChild(transfer);
    const onKeyDown = renderer!.root.findByType("section").props.onKeyDown;
    const tab = { key: "Tab", currentTarget: host, shiftKey: false, preventDefault: vi.fn() };
    doc.activeElement = answer;
    onKeyDown(tab);
    expect(tab.preventDefault).not.toHaveBeenCalled();
    doc.activeElement = transfer;
    onKeyDown(tab);
    expect(tab.preventDefault).toHaveBeenCalledOnce();
    expect(doc.activeElement).toBe(cancel);
    doc.activeElement = answer;
    act(() => renderer!.unmount());
    renderer = undefined;
    expect(doc.activeElement).toBe(cancel);
  });
});
