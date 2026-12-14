import { Component, type ReactNode } from "react";
import { notifyCallPopupRuntimeError } from "../utils/callPopupLifecycle";
import { reportRuntimeError } from "../utils/runtimeErrors";

export function RuntimeErrorFallback() {
  return (
    <div role="alert" className="flex min-h-screen flex-col items-center justify-center gap-4 bg-surface-950 p-6 text-center text-surface-100">
      <p>This window ran into a problem.</p>
      <button type="button" className="btn-primary" onClick={() => window.location.reload()}>Reload this window</button>
    </div>
  );
}

export class RuntimeErrorBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  componentDidCatch(error: unknown) {
    reportRuntimeError("render_error", error);
    try { notifyCallPopupRuntimeError(); } catch { /* Keep the safe fallback usable. */ }
  }
  render() { return this.state.failed ? <RuntimeErrorFallback /> : this.props.children; }
}
