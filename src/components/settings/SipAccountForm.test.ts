import { createElement, type ComponentProps } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { DEFAULT_ACCOUNT_FORM } from "../../utils/accountForm";
import { SipAccountForm } from "./SipAccountForm";

function renderForm(overrides: Partial<ComponentProps<typeof SipAccountForm>> = {}) {
  return renderToStaticMarkup(
    createElement(SipAccountForm, {
      values: {
        ...DEFAULT_ACCOUNT_FORM,
        label: "Work",
        server: "pbx.example.invalid",
        username: "1001",
      },
      errors: {},
      generalError: null,
      unsupportedCapabilities: [],
      editing: false,
      hasStoredPassword: false,
      passwordReentryRequired: false,
      activeRegistration: false,
      dirty: true,
      saving: false,
      onChange: vi.fn(),
      onConnectionChange: vi.fn(),
      onBlur: vi.fn(),
      onSubmit: vi.fn(),
      onCancel: vi.fn(),
      onUseSupportedSettings: vi.fn(),
      ...overrides,
    })
  );
}

describe("SipAccountForm", () => {
  it("renders a semantic supported-only account form with associated labels", () => {
    const markup = renderForm();

    expect(markup).toContain("<form");
    expect(markup).toContain('for="account-label"');
    expect(markup).toContain('id="account-label"');
    expect(markup).toContain('for="account-server"');
    expect(markup).toContain('aria-required="true"');
    expect(markup).toContain("Registration options");
    expect(markup).toContain("Allow registration");
    expect(markup).not.toContain("automatically when the application starts");
    expect(markup).toContain('type="submit"');
    expect(markup).toContain('for="account-connection"');
    expect(markup).toContain('value="udp" selected=""');
    expect(markup).toContain("TLS + SRTP (recommended)");
    expect(markup).toContain("TLS only (plain audio)");
    expect(markup).toContain("UDP + RTP (default)");
    expect(markup).toContain("TCP + RTP (unencrypted)");
    expect(markup).toContain("UDP + TCP (by request size)");
    expect(markup).toContain("Default is 5060.");
    expect(markup).toContain("Calls and messages are unencrypted.");
    expect(markup).not.toContain("trusted server certificate");
    expect(markup).not.toContain("Outbound proxy");
    expect(markup).not.toContain("Caller ID");
    expect(markup).not.toContain("Session Timers");
  });

  it("shows editable registration intervals when customized", () => {
    const markup = renderForm({
      editing: true,
      values: {
        ...DEFAULT_ACCOUNT_FORM,
        label: "Work",
        server: "pbx.example.invalid",
        username: "1001",
        keepAlive: "25",
      },
    });

    expect(markup).toContain('for="account-register-refresh"');
    expect(markup).toContain('for="account-keep-alive"');
    expect(markup).toContain("Enter 0 to turn it off");
  });

  it("describes stored-password replacement without rendering the secret", () => {
    const markup = renderForm({ editing: true, hasStoredPassword: true });

    expect(markup).toContain("A password is stored. Leave blank to keep it");
    expect(markup).toContain('aria-label="Show entered password"');
    expect(markup).not.toContain("hasPassword");
  });

  it("requires password re-entry after registrar or authentication identity changes", () => {
    const markup = renderForm({
      editing: true,
      hasStoredPassword: true,
      passwordReentryRequired: true,
    });

    expect(markup).toContain("Re-enter the password because the registrar");
    expect(markup).toContain('id="account-password"');
    expect(markup).toContain('aria-required="true"');
  });

  it("associates errors and exposes reconnect and legacy remediation states", () => {
    const markup = renderForm({
      errors: { server: "Enter a registrar server." },
      activeRegistration: true,
      unsupportedCapabilities: ["Outbound proxy routing is not available"],
    });

    expect(markup).toContain('aria-invalid="true"');
    expect(markup).toContain('aria-describedby="account-server-help account-server-error"');
    expect(markup).toContain("Reconnect required");
    expect(markup).toContain("Unsupported account settings");
    expect(markup).toContain("Use supported settings");
  });
});
