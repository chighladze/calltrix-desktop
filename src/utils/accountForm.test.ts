import { describe, expect, it } from "vitest";
import type { Account } from "../types";
import {
  accountAuthenticationBindingChanged,
  accountFormToPayload,
  accountToFormValues,
  DEFAULT_ACCOUNT_FORM,
  firstAccountFormErrorField,
  getAccountBackendFieldErrors,
  validateAccountForm,
  withConnectionPreset,
} from "./accountForm";
import { CONNECTION_PRESETS } from "./productCapabilities";

function validForm() {
  return {
    ...DEFAULT_ACCOUNT_FORM,
    label: " Work ",
    server: " pbx.example.invalid ",
    username: " 1001 ",
    password: " password with spaces ",
    domain: " example.invalid ",
    authId: " auth-1001 ",
    displayName: " Agent One ",
    dialingPrefix: " 9 ",
  };
}

describe("SIP account form", () => {
  it("maps an account to editable string drafts without exposing its password", () => {
    const account: Account = {
      id: "account-1",
      label: "Work",
      server: "pbx.example.invalid",
      port: 5070,
      username: "1001",
      domain: "example.invalid",
      authId: "auth-1001",
      hasPassword: true,
      displayName: "Agent One",
      dialingPrefix: "9",
      proxy: "",
      transport: "udp",
      srtp: "disabled",
      iceEnabled: false,
      stunServer: "",
      keepAlive: 25,
      registerRefresh: 600,
      publishPresence: false,
      enabled: true,
    };

    expect(accountToFormValues(account)).toMatchObject({
      port: "5070",
      transport: "udp",
      srtp: "disabled",
      password: "",
      keepAlive: "25",
      registerRefresh: "600",
    });
  });

  it("normalizes text and numeric drafts into the exact account payload", () => {
    expect(accountFormToPayload(validForm())).toMatchObject({
      label: "Work",
      server: "pbx.example.invalid",
      port: 5060,
      transport: "udp",
      srtp: "disabled",
      username: "1001",
      password: " password with spaces ",
      domain: "example.invalid",
      authId: "auth-1001",
      displayName: "Agent One",
      dialingPrefix: "9",
      keepAlive: 15,
      registerRefresh: 300,
    });
  });

  it("changes transport and media together, preserving nonstandard ports", () => {
    const [udp, tcp, mixed, tlsOnly, secure] = CONNECTION_PRESETS;
    const protectedForm = withConnectionPreset(validForm(), secure);
    expect(accountFormToPayload(protectedForm)).toMatchObject({
      port: 5061, transport: "tls", srtp: "required",
    });
    expect(withConnectionPreset(protectedForm, udp)).toEqual(validForm());
    expect(accountFormToPayload(withConnectionPreset(validForm(), tlsOnly))).toMatchObject({
      port: 5061, transport: "tls", srtp: "disabled",
    });
    for (const preset of [udp, tcp, mixed]) {
      expect(accountFormToPayload(withConnectionPreset(protectedForm, preset))).toMatchObject({
        port: 5060, transport: preset.transport, srtp: "disabled",
      });
      expect(withConnectionPreset({ ...protectedForm, port: "5443" }, preset).port).toBe("5443");
    }
    expect(withConnectionPreset({ ...validForm(), port: "5150" }, secure).port).toBe("5150");
  });

  it("accepts disabled or bounded keep-alive and rejects invalid numeric drafts", () => {
    for (const keepAlive of ["0", "5", "15", "3600"]) {
      expect(validateAccountForm({ ...validForm(), keepAlive })).toEqual({});
    }

    expect(validateAccountForm({ ...validForm(), port: "" }).port).toMatch(/whole number/i);
    expect(validateAccountForm({ ...validForm(), port: "0" }).port).toMatch(/between 1 and 65535/i);
    expect(validateAccountForm({ ...validForm(), registerRefresh: "59" }).registerRefresh).toMatch(
      /between 60 and 86400/i
    );
    expect(validateAccountForm({ ...validForm(), keepAlive: "4" }).keepAlive).toMatch(
      /between 5 and 3600/i
    );
  });

  it("associates identity and injection-shaped values with their fields", () => {
    const errors = validateAccountForm({
      ...validForm(),
      label: " ",
      server: "pbx.invalid:5070",
      username: "1001@invalid",
      authId: "auth user",
      displayName: 'Agent "One"',
    });

    expect(errors.label).toMatch(/required/i);
    expect(errors.server).toMatch(/unsupported/i);
    expect(errors.username).toMatch(/unsupported/i);
    expect(errors.authId).toMatch(/unsupported/i);
    expect(errors.displayName).toMatch(/unsupported/i);
    expect(firstAccountFormErrorField(errors)).toBe("label");

    expect(
      validateAccountForm({ ...validForm(), server: "pbx.invalid\r\nX-Evil: yes" }).server
    ).toMatch(/unsupported/i);
  });

  it("maps authoritative backend validation to the affected field", () => {
    expect(getAccountBackendFieldErrors("SIP domain contains unsupported characters")).toEqual({
      domain: "SIP domain contains unsupported characters",
    });
    expect(
      getAccountBackendFieldErrors("Keep-alive interval must be 0 or between 5 and 3600 seconds")
    ).toEqual({
      keepAlive: "Keep-alive interval must be 0 or between 5 and 3600 seconds",
    });
  });

  it("requires an explicit password when the authentication binding changes", () => {
    const account: Account = {
      id: "account-1",
      label: "Work",
      server: "pbx.example.invalid",
      port: 5060,
      username: "1001",
      domain: "example.invalid",
      authId: "auth-1001",
      hasPassword: true,
      displayName: "Agent One",
      dialingPrefix: "9",
      proxy: "",
      transport: "udp",
      srtp: "disabled",
      iceEnabled: false,
      stunServer: "",
      keepAlive: 15,
      registerRefresh: 300,
      publishPresence: false,
      enabled: true,
    };
    const values = accountToFormValues(account);

    expect(accountAuthenticationBindingChanged(account, values)).toBe(false);
    for (const transport of ["tcp", "udpTcp", "tls"] as const) {
      expect(accountAuthenticationBindingChanged(account, { ...values, transport })).toBe(true);
    }
    expect(accountAuthenticationBindingChanged(
      { ...account, transport: "tls" }, { ...values, transport: "tls", srtp: "required" },
    )).toBe(true);
    expect(
      accountAuthenticationBindingChanged(account, { ...values, server: "other.example.invalid" })
    ).toBe(true);
    expect(accountAuthenticationBindingChanged(account, { ...values, dialingPrefix: "0" })).toBe(
      false
    );
  });
});
