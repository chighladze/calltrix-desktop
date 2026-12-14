import { describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
vi.mock("../utils/runtimeErrors", () => ({ reportRuntimeError: vi.fn() }));
vi.mock("../utils/callPopupLifecycle", () => ({ notifyCallPopupRuntimeError: vi.fn() }));
import { RuntimeErrorBoundary } from "./RuntimeErrorBoundary";
import { reportRuntimeError } from "../utils/runtimeErrors";
import { notifyCallPopupRuntimeError } from "../utils/callPopupLifecycle";

describe("D12 React boundary", () => {
  it("reports caught errors and keeps popup recovery connected", () => {
    const error = new TypeError("private customer data");
    const boundary = new RuntimeErrorBoundary({ children: <p>Healthy</p> });
    expect(renderToStaticMarkup(boundary.render())).toContain("Healthy");
    boundary.state = RuntimeErrorBoundary.getDerivedStateFromError();
    boundary.componentDidCatch(error);
    expect(reportRuntimeError).toHaveBeenCalledWith("render_error", error);
    expect(notifyCallPopupRuntimeError).toHaveBeenCalledOnce();
    const html = renderToStaticMarkup(boundary.render());
    expect(html).toContain('role="alert"'); expect(html).toContain("Reload this window");
    expect(html).not.toMatch(/private|Healthy/);
  });
});
