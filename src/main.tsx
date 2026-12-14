import { getCurrentWindow } from "@tauri-apps/api/window";
import ReactDOM from "react-dom/client";
import App from "./App";
import { RuntimeErrorBoundary } from "./components/RuntimeErrorBoundary";
import "./styles/globals.css";
import { windowApi } from "./utils/api";
import { installCallPopupErrorForwarding } from "./utils/callPopupLifecycle";
import { installRuntimeErrorHandlers, reportRuntimeError } from "./utils/runtimeErrors";
import {
  MAIN_WINDOW_POSITION_KEY,
  canUseTauriWindowApi,
  isPersistableMainWindowPosition,
  parseStoredWindowPosition,
  shouldPersistMainWindowPosition,
} from "./utils/windowPosition";

const cleanupRuntime = installRuntimeErrorHandlers(window);
const cleanupPopup = installCallPopupErrorForwarding();
const root = ReactDOM.createRoot(document.getElementById("root") as HTMLElement);
root.render(<RuntimeErrorBoundary><App /></RuntimeErrorBoundary>);

if (canUseTauriWindowApi(window)) {
  const currentWindow = getCurrentWindow();
  if (shouldPersistMainWindowPosition(currentWindow.label)) {
    void (async () => {
      let position = null;
      try { position = parseStoredWindowPosition(localStorage.getItem(MAIN_WINDOW_POSITION_KEY)); }
      catch { /* Storage may be unavailable. Native restoration uses a safe fallback. */ }
      try { await windowApi.restoreMainWindowPosition(position); }
      catch (error) { reportRuntimeError("bootstrap_error", error); }
    })();
    void currentWindow.onMoved(({ payload }) => {
      if (!isPersistableMainWindowPosition(payload)) return;
      try { localStorage.setItem(MAIN_WINDOW_POSITION_KEY, JSON.stringify(payload)); }
      catch { /* Position persistence is best effort. */ }
    }).catch(() => undefined);
  }
}
if (import.meta.hot) import.meta.hot.dispose(() => { cleanupRuntime(); cleanupPopup(); });
