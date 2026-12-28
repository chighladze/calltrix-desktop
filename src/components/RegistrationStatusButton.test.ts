import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { RegistrationStatusButton } from "./RegistrationStatusButton";
import { friendlyRegistrationMessage, HANDOVER_UNCONFIRMED } from "../utils/sipRegistration";
import { registrationActionError } from "../utils/registrationStatusToggle";
import { connectionPreset, DEFAULT_CONNECTION_PRESET, SECURE_CONNECTION_PRESET } from "../utils/productCapabilities";

function renderButton(
  props: Partial<Parameters<typeof RegistrationStatusButton>[0]> = {},
) {
  return renderToStaticMarkup(
    createElement(RegistrationStatusButton, {
      status: "unregistered",
      preset: DEFAULT_CONNECTION_PRESET,
      canToggle: true,
      pendingAction: null,
      blockedByOtherAccount: false,
      errorMessage: null,
      operationError: null,
      onToggle: () => undefined,
      ...props,
    }),
  );
}

describe("RegistrationStatusButton", () => {
  it("warns before connecting and retrying without adding a confirmation step", () => {
    for (const markup of [
      renderButton(),
      renderButton({ preset: connectionPreset({ transport: "tcp", srtp: "disabled" }) }),
      renderButton({ preset: connectionPreset({ transport: "udpTcp", srtp: "disabled" }) }),
      renderButton({ status: { error: { message: "Timeout" } }, errorMessage: "Timeout" }),
    ]) {
      expect(markup).toContain("lucide-lock-open");
      expect(markup).toContain(">Unencrypted<");
      expect(markup).not.toContain("<br");
      expect(markup).toContain("peer-focus-visible:block");
      expect(markup).toContain('title="Use a trusted test network only.');
      expect(markup).toContain("Use a trusted test network only. Calls and messages are unencrypted.");
      expect(markup.match(/<button /g)).toHaveLength(1);
      expect(markup).not.toContain(' disabled=""');
    }
  });

  it("distinguishes TLS signaling alone from an SRTP requirement before connecting", () => {
    const secure = renderButton({ preset: SECURE_CONNECTION_PRESET });
    expect(secure).not.toContain("Unencrypted");
    expect(secure).toContain("trusted server certificate");
    const tls = renderButton({ preset: connectionPreset({ transport: "tls", srtp: "disabled" }) });
    expect(tls).toContain("Plain audio");
    expect(tls).toContain("Audio is unencrypted");
    expect(tls).not.toContain("messages are unencrypted");
  });

  it("hides the connection warning when the next action cannot register", () => {
    expect(renderButton({ status: "registered" })).not.toContain("Unencrypted");
    expect(renderButton({ status: "unregisterFailed" })).not.toContain("Unencrypted");
    expect(renderButton({ canToggle: false })).not.toContain("Unencrypted");
    expect(renderButton({ pendingAction: "go-online" })).not.toContain("Unencrypted");
    expect(renderButton({ blockedByOtherAccount: true })).not.toContain("Unencrypted");
  });

  it("prioritizes the disconnection evidence in the tooltip and accessible text", () => {
    const reason = "Timed out waiting for the SIP server to confirm disconnection.";
    const fallback = registrationActionError("go-offline", "private endpoint");
    const markup = renderButton({ status: "unregisterFailed", errorMessage: reason, operationError: fallback });
    expect(markup).toContain(`title="${reason}"`);
    expect(markup).toContain(`${reason} Press to retry going offline.`);
    expect(markup).not.toContain(fallback);
    expect(markup).not.toContain('disabled=""');
  });

  it("preserves the handover recovery message in the dialer tooltip", () => {
    const markup = renderButton({
      status: { error: { message: HANDOVER_UNCONFIRMED } },
      errorMessage: friendlyRegistrationMessage(HANDOVER_UNCONFIRMED),
    });
    expect(markup).toContain(`title="${HANDOVER_UNCONFIRMED}"`);
    const offline = registrationActionError("go-offline", "private endpoint");
    const retry = renderButton({ status: "unregisterFailed", operationError: offline });
    expect(retry).toContain(`title="${offline}"`);
    expect(retry).not.toContain("private endpoint");
  });
  it("keeps unconfirmed unregister distinct from Offline and permits retry", () => {
    const pending = renderButton({ status: "unregistering" });
    expect(pending).toContain("Disconnecting");
    expect(pending).toContain('aria-busy="true"');
    const failed = renderButton({ status: "unregisterFailed" });
    expect(failed).toContain("Unconfirmed");
    expect(failed).toContain('title="Retry going offline"');
    expect(failed).not.toContain(">Offline<");
  });
  it("shows the current Offline state and describes the direct action", () => {
    const markup = renderButton();

    expect(markup).toContain(">Offline<");
    expect(markup).toContain('aria-label="SIP online status"');
    expect(markup).toContain('aria-pressed="false"');
    expect(markup).toContain('title="Go online"');
    expect(markup).toContain("Current status Offline. Press to go online.");
    expect(markup).not.toContain("Chevron");
  });

  it("shows Online as a pressed toggle whose next action is offline", () => {
    const markup = renderButton({ status: "registered" });

    expect(markup).toContain(">Online<");
    expect(markup).toContain('aria-pressed="true"');
    expect(markup).toContain('title="Go offline"');
    expect(markup).toContain("Current status Online. Press to go offline.");
  });

  it("disables repeated input and exposes busy state while connecting", () => {
    const markup = renderButton({
      status: "registering",
      pendingAction: "go-online",
    });

    expect(markup).toContain(">Connecting…<");
    expect(markup).toContain(" disabled");
    expect(markup).toContain('aria-busy="true"');
    expect(markup).toContain("motion-reduce:animate-none");
  });

  it("shows a fixed-width disconnecting state without claiming Offline", () => {
    const markup = renderButton({
      status: "registered",
      pendingAction: "go-offline",
    });

    expect(markup).toContain(">Disconnecting…<");
    expect(markup).toContain('aria-pressed="true"');
    expect(markup).toContain("h-6");
    expect(markup).toContain("w-[60px]");
  });

  it("keeps registration errors retryable and visible without changing the terminal label", () => {
    const markup = renderButton({
      status: { error: { message: "Request Timeout" } },
      errorMessage: "Timeout",
    });

    expect(markup).toContain(">Offline<");
    expect(markup).toContain("Offline — Timeout. Click to retry.");
    expect(markup).toContain(
      "Current status Offline. Registration failed: Timeout. Press to retry.",
    );
    expect(markup).toContain(
      "SIP status Offline. Registration failed: Timeout. Press to retry.",
    );
    expect(markup).toContain("lucide-circle-alert");
  });

  it("exposes a global busy state while another account command finishes", () => {
    const markup = renderButton({ blockedByOtherAccount: true });

    expect(markup).toContain(">Updating…<");
    expect(markup).toContain(" disabled");
    expect(markup).toContain('aria-busy="true"');
    expect(markup).toContain(
      "Finishing a SIP status change for another account.",
    );
  });

  it("announces an unregister failure even though the account stays Online", () => {
    const markup = renderButton({
      status: "registered",
      operationError: "Could not go offline. Please try again.",
    });

    expect(markup).toContain(">Online<");
    expect(markup).toContain(
      "SIP status Online. Could not go offline. Please try again. Press to retry.",
    );
  });

  it("uses a native disabled state when no account is selected", () => {
    const markup = renderButton({ canToggle: false });

    expect(markup).toContain(">No account<");
    expect(markup).toContain(" disabled");
    expect(markup).toContain(
      'title="Add a SIP account to enable status control"',
    );
  });

  it("includes reduced-motion and tactile press feedback", () => {
    const markup = renderButton();

    expect(markup).toContain("rounded-lg");
    expect(markup).not.toContain("gap-1 rounded-full border");
    expect(markup).toContain("motion-safe:enabled:active:translate-y-px");
    expect(markup).toContain("motion-safe:enabled:active:scale-[0.97]");
    expect(markup).toContain("motion-reduce:transition-none");
    expect(markup).toContain("focus-visible:ring-2");
  });
});
