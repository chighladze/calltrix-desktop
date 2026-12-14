import { describe, expect, it } from "vitest";
import incomingCapability from "../../src-tauri/capabilities/incoming-call.json";
import incomingCommands from "../../src-tauri/permissions/incoming-call-commands.toml?raw";
import mainCapability from "../../src-tauri/capabilities/default.json";
import mainCommands from "../../src-tauri/permissions/main-commands.toml?raw";
import popupLifecycleSource from "./callPopupLifecycle.ts?raw";
import popupPositionSource from "./popupWindowPosition.ts?raw";

describe("Incoming call popup capability", () => {
  it("enumerates webviews under the existing main capability", () => {
    expect(mainCapability.permissions).toContain("core:webview:allow-get-all-webviews");
    expect(mainCapability.permissions).not.toContain("core:window:allow-get-all-windows");
    expect(popupLifecycleSource).not.toMatch(/getAllWebviewWindows|WebviewWindow\.getByLabel/);
  });

  it("grants exact-call recovery without exposing the broad active-call list", () => {
    expect(incomingCapability.permissions).toContain("incoming-call-commands");
    expect(incomingCommands).toContain('"get_incoming_call_status"');
    expect(incomingCommands).not.toContain('"get_active_calls"');
  });

  it("uses caller-scoped reporting and allowed closure without broad event or destroy permissions", () => {
    expect(incomingCommands).toContain('"report_call_popup_lifecycle"');
    expect(mainCommands).not.toContain('"report_call_popup_lifecycle"');
    expect(incomingCapability.permissions).not.toContain("core:event:allow-emit-to");
    expect(mainCapability.permissions).not.toContain("core:window:allow-destroy");
    expect(mainCapability.permissions).toContain("core:window:allow-close");
    expect(popupLifecycleSource).not.toMatch(/\bemitTo\b/);
    expect(popupPositionSource).not.toMatch(/\.destroy\s*\(/);
    expect(popupPositionSource).not.toMatch(/\.show\s*\(/);
  });
});
