import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AppNotificationItem } from "../utils/appNotifications";
import { AppNotificationRegion } from "./StartupRecoveryBanner";

function item(sequence: number, overrides: Partial<AppNotificationItem> = {}): AppNotificationItem {
  return { id: `notice-${sequence}`, sequence, source: "startup-recovery", tone: "warning", title: `Recovery ${sequence}`, message: "Review the recovered settings.", dismissible: true, ...overrides };
}
let renderer: ReactTestRenderer | undefined;
afterEach(() => { act(() => renderer?.unmount()); renderer = undefined; });
function mount(notifications: AppNotificationItem[]) {
  const dismiss = vi.fn(); const focus = vi.fn(); const emptyFocus = vi.fn();
  const render = (items: AppNotificationItem[]) => <AppNotificationRegion notifications={items} onDismiss={dismiss} onEmptyFocus={emptyFocus} />;
  act(() => { renderer = create(render(notifications), { createNodeMock: () => ({ focus }) }); });
  return {
    dismiss, focus, emptyFocus,
    root: () => renderer!.root,
    button: (label: string) => renderer!.root.findByProps({ "aria-label": label }),
    update: (items: AppNotificationItem[]) => act(() => renderer!.update(render(items))),
  };
}
describe("application notification region", () => {
  it("takes no space when empty", () => {
    mount([]);
    expect(renderer!.toJSON()).toBeNull();
  });

  it("keeps all notices accessible in bounded details and supports explicit selection", () => {
    const items = Array.from({ length: 8 }, (_, index) => item(index + 1));
    const view = mount(items);
    act(() => view.button("Show notification details").props.onClick());
    expect(view.root().findAllByType("li")).toHaveLength(8);
    expect(view.root().findByProps({ id: view.button("Hide notification details").props["aria-controls"] }).props.className).toContain("max-h-36 overflow-y-auto");
    act(() => view.button("Select Startup recovery notification 8").props.onClick());
    expect(view.button("Select Startup recovery notification 8").props["aria-pressed"]).toBe(true);
    view.update([...items, item(9, { source: "notes-window", tone: "error", title: "Notes window unavailable" })]);
    expect(view.button("Select Notes notification 1").props["aria-pressed"]).toBe(true);
  });

  it("announces pending/error transitions and never exposes a dismiss control for unconfirmed work", () => {
    const pending = item(1, { source: "incoming-action", tone: "pending", title: "Answering incoming call…", dismissible: false });
    const view = mount([pending]);
    expect(view.root().findByProps({ role: "status" })).toBeDefined();
    expect(view.root().findAllByProps({ "aria-label": "Dismiss selected notification" })).toHaveLength(0);
    view.update([{ ...pending, tone: "warning", title: "Answer is still being confirmed" }]);
    expect(view.root().findAllByProps({ "aria-label": "Dismiss selected notification" })).toHaveLength(0);
    view.update([{ ...pending, tone: "error", dismissible: true, title: "Could not answer incoming call" }]);
    expect(view.root().findByProps({ role: "alert" })).toBeDefined();
    act(() => view.button("Dismiss selected notification").props.onClick({ detail: 0 }));
    expect(view.dismiss).toHaveBeenCalledWith(pending.id);
    expect(view.emptyFocus).toHaveBeenCalledOnce();
  });

  it("returns keyboard focus to Details after dismissal when notices remain", () => {
    const view = mount([item(1), item(2)]);
    act(() => view.button("Dismiss selected notification").props.onClick({ detail: 0 }));
    expect(view.dismiss).toHaveBeenCalledWith("notice-2");
    expect(view.focus).toHaveBeenCalledOnce();
    expect(view.emptyFocus).not.toHaveBeenCalled();
    view.update([item(1)]);
    expect(view.button("Show notification details")).toBeDefined();
  });

  it("closes only details on Escape and restores the disclosure button focus", () => {
    const view = mount([item(1)]);
    act(() => view.button("Show notification details").props.onClick());
    const event = { key: "Escape", preventDefault: vi.fn(), stopPropagation: vi.fn() };
    act(() => view.root().findByType("section").props.onKeyDown(event));
    expect(event.preventDefault).toHaveBeenCalledOnce();
    expect(event.stopPropagation).toHaveBeenCalledOnce();
    expect(view.focus).toHaveBeenCalledOnce();
    expect(view.dismiss).not.toHaveBeenCalled();
    expect(view.button("Show notification details").props["aria-expanded"]).toBe(false);
  });

  it("keeps full local details out of accessible control labels", () => {
    const message = "Synthetic recovery details " + "x".repeat(240);
    const view = mount([item(1, { message })]);
    act(() => view.button("Show notification details").props.onClick());
    expect(view.root().findByType("p").children.join("")).toBe(message);
    for (const node of view.root().findAll(node => typeof node.props["aria-label"] === "string")) {
      expect(node.props["aria-label"]).not.toContain(message);
    }
  });

  it("recovers keyboard focus when completion automatically removes a focused notice", () => {
    const view = mount([item(1), item(2, { source: "incoming-action", tone: "pending", dismissible: false })]);
    act(() => view.button("Show notification details").props.onClick());
    act(() => view.button("Select Incoming call notification 1").props.onFocus());
    view.update([item(1)]);
    expect(view.focus).toHaveBeenCalledOnce();
    act(() => view.button("Hide notification details").props.onFocus());
    view.update([]);
    expect(view.emptyFocus).toHaveBeenCalledOnce();
  });

  it("does not move focus when notifications resolve after the user leaves the region", () => {
    const view = mount([item(1)]);
    act(() => view.button("Show notification details").props.onFocus());
    act(() => view.root().findByType("section").props.onBlurCapture({ relatedTarget: {}, currentTarget: { contains: () => false } }));
    view.update([]);
    expect(view.focus).not.toHaveBeenCalled();
    expect(view.emptyFocus).not.toHaveBeenCalled();
  });
});
