import type { Account, AccountPayload, SrtpMode, Transport } from "../types";
import { DEFAULT_CONNECTION_PRESET, type SipConnectionPreset } from "./productCapabilities";
import {
  getDialingPrefixBackendError,
  getDialingPrefixValidationError,
  normalizeDialingPrefix,
} from "./dialingPrefix";

export const ACCOUNT_LABEL_MAX_CHARACTERS = 128;
export const ACCOUNT_HOST_MAX_CHARACTERS = 255;
export const ACCOUNT_USER_MAX_CHARACTERS = 128;
export const ACCOUNT_DISPLAY_NAME_MAX_CHARACTERS = 128;
export const ACCOUNT_PASSWORD_MAX_CHARACTERS = 1024;
export const MIN_REGISTER_REFRESH_SECONDS = 60;
export const MAX_REGISTER_REFRESH_SECONDS = 86_400;
export const MIN_KEEP_ALIVE_SECONDS = 5;
export const MAX_KEEP_ALIVE_SECONDS = 3_600;

export interface AccountFormValues {
  label: string;
  server: string;
  port: string;
  username: string;
  password: string;
  domain: string;
  authId: string;
  displayName: string;
  dialingPrefix: string;
  proxy: string;
  transport: Transport;
  srtp: SrtpMode;
  iceEnabled: boolean;
  stunServer: string;
  keepAlive: string;
  registerRefresh: string;
  publishPresence: boolean;
  enabled: boolean;
}

export type AccountFormField =
  | "label"
  | "server"
  | "port"
  | "username"
  | "password"
  | "domain"
  | "authId"
  | "displayName"
  | "dialingPrefix"
  | "keepAlive"
  | "registerRefresh";

export type AccountFormErrors = Partial<Record<AccountFormField, string>>;

export const ACCOUNT_FORM_FIELD_ORDER: readonly AccountFormField[] = [
  "label",
  "server",
  "port",
  "username",
  "domain",
  "authId",
  "password",
  "displayName",
  "dialingPrefix",
  "registerRefresh",
  "keepAlive",
];

export const DEFAULT_ACCOUNT_FORM: AccountFormValues = {
  label: "",
  server: "",
  port: DEFAULT_CONNECTION_PRESET.port,
  username: "",
  password: "",
  domain: "",
  authId: "",
  displayName: "",
  dialingPrefix: "",
  proxy: "",
  transport: DEFAULT_CONNECTION_PRESET.transport,
  srtp: DEFAULT_CONNECTION_PRESET.srtp,
  iceEnabled: false,
  stunServer: "",
  keepAlive: "15",
  registerRefresh: "300",
  publishPresence: false,
  enabled: true,
};

export function withConnectionPreset(
  values: AccountFormValues,
  preset: SipConnectionPreset,
): AccountFormValues {
  const defaultPort = values.transport === "tls" ? "5061" : "5060";
  const port = values.port.trim();
  return {
    ...values,
    transport: preset.transport,
    srtp: preset.srtp,
    port: !port || port === defaultPort ? preset.port : values.port,
  };
}

function validateHost(label: string, rawValue: string, required: boolean): string | null {
  const value = rawValue.trim();
  if (!value) return required ? `${label} is required.` : null;
  if (value.length > ACCOUNT_HOST_MAX_CHARACTERS) {
    return `${label} must be ${ACCOUNT_HOST_MAX_CHARACTERS} characters or fewer.`;
  }
  if (
    [...value].some(
      (character) =>
        /\s/.test(character) ||
        character.charCodeAt(0) > 127 ||
        character.charCodeAt(0) < 32 ||
        character.charCodeAt(0) === 127 ||
        '@<>"\\/?#;:'.includes(character)
    )
  ) {
    return `${label} contains unsupported characters.`;
  }
  return null;
}

function validateInteger(
  label: string,
  value: string,
  minimum: number,
  maximum: number
): string | null {
  const trimmed = value.trim();
  if (!/^\d+$/.test(trimmed)) return `${label} must be a whole number.`;
  const parsed = Number(trimmed);
  if (!Number.isSafeInteger(parsed) || parsed < minimum || parsed > maximum) {
    return `${label} must be between ${minimum} and ${maximum}.`;
  }
  return null;
}

export function accountToFormValues(account: Account): AccountFormValues {
  return {
    label: account.label,
    server: account.server,
    port: String(account.port),
    username: account.username,
    password: "",
    domain: account.domain,
    authId: account.authId,
    displayName: account.displayName,
    dialingPrefix: account.dialingPrefix,
    proxy: account.proxy,
    transport: account.transport,
    srtp: account.srtp,
    iceEnabled: account.iceEnabled,
    stunServer: account.stunServer,
    keepAlive: String(account.keepAlive),
    registerRefresh: String(account.registerRefresh),
    publishPresence: account.publishPresence,
    enabled: account.enabled,
  };
}

export function validateAccountForm(values: AccountFormValues): AccountFormErrors {
  const errors: AccountFormErrors = {};
  const label = values.label.trim();
  if (!label) {
    errors.label = "Account name is required.";
  } else if (label.length > ACCOUNT_LABEL_MAX_CHARACTERS) {
    errors.label = `Account name must be ${ACCOUNT_LABEL_MAX_CHARACTERS} characters or fewer.`;
  } else if (
    [...label].some((character) => character.charCodeAt(0) < 32 || character.charCodeAt(0) === 127)
  ) {
    errors.label = "Account name contains an unsupported control character.";
  }

  const serverError = validateHost("SIP registrar", values.server, true);
  if (serverError) errors.server = serverError;

  const portError = validateInteger("Port", values.port, 1, 65_535);
  if (portError) errors.port = portError;

  const username = values.username.trim();
  if (!username) {
    errors.username = "SIP username is required.";
  } else if (username.length > ACCOUNT_USER_MAX_CHARACTERS) {
    errors.username = `SIP username must be ${ACCOUNT_USER_MAX_CHARACTERS} characters or fewer.`;
  } else if (!/^[A-Za-z0-9_.!~*'()+#-]+$/.test(username)) {
    errors.username = "SIP username contains unsupported characters.";
  }

  const domainError = validateHost("SIP domain", values.domain, false);
  if (domainError) errors.domain = domainError;

  const authId = values.authId.trim();
  if (authId.length > ACCOUNT_USER_MAX_CHARACTERS) {
    errors.authId = `Authentication username must be ${ACCOUNT_USER_MAX_CHARACTERS} characters or fewer.`;
  } else if (
    [...authId].some(
      (character) =>
        /\s/.test(character) ||
        character.charCodeAt(0) < 32 ||
        character.charCodeAt(0) === 127 ||
        '"\\'.includes(character)
    )
  ) {
    errors.authId = "Authentication username contains unsupported characters.";
  }

  if (values.password.length > ACCOUNT_PASSWORD_MAX_CHARACTERS) {
    errors.password = `Password must be ${ACCOUNT_PASSWORD_MAX_CHARACTERS} characters or fewer.`;
  }

  const displayName = values.displayName.trim();
  if (displayName.length > ACCOUNT_DISPLAY_NAME_MAX_CHARACTERS) {
    errors.displayName = `Display name must be ${ACCOUNT_DISPLAY_NAME_MAX_CHARACTERS} characters or fewer.`;
  } else if (
    [...displayName].some(
      (character) =>
        character.charCodeAt(0) < 32 ||
        character.charCodeAt(0) === 127 ||
        '"\\<>'.includes(character)
    )
  ) {
    errors.displayName = "Display name contains unsupported characters.";
  }

  const prefixError = getDialingPrefixValidationError(values.dialingPrefix);
  if (prefixError) errors.dialingPrefix = prefixError;

  const refreshError = validateInteger(
    "Registration refresh",
    values.registerRefresh,
    MIN_REGISTER_REFRESH_SECONDS,
    MAX_REGISTER_REFRESH_SECONDS
  );
  if (refreshError) errors.registerRefresh = refreshError;

  const keepAlive = values.keepAlive.trim();
  if (!/^\d+$/.test(keepAlive)) {
    errors.keepAlive = "Keep-alive interval must be a whole number.";
  } else if (Number(keepAlive) !== 0) {
    const keepAliveError = validateInteger(
      "Keep-alive interval",
      keepAlive,
      MIN_KEEP_ALIVE_SECONDS,
      MAX_KEEP_ALIVE_SECONDS
    );
    if (keepAliveError) errors.keepAlive = keepAliveError;
  }

  return errors;
}

export function accountFormToPayload(values: AccountFormValues): AccountPayload {
  return {
    label: values.label.trim(),
    server: values.server.trim(),
    port: Number(values.port.trim()),
    username: values.username.trim(),
    password: values.password,
    domain: values.domain.trim(),
    authId: values.authId.trim(),
    displayName: values.displayName.trim(),
    dialingPrefix: normalizeDialingPrefix(values.dialingPrefix),
    proxy: values.proxy.trim(),
    transport: values.transport,
    srtp: values.srtp,
    iceEnabled: values.iceEnabled,
    stunServer: values.stunServer.trim(),
    keepAlive: Number(values.keepAlive.trim()),
    registerRefresh: Number(values.registerRefresh.trim()),
    publishPresence: values.publishPresence,
    enabled: values.enabled,
  };
}

export function accountAuthenticationBindingChanged(
  account: Account,
  values: AccountFormValues
): boolean {
  return (
    account.server !== values.server.trim() ||
    account.port !== Number(values.port.trim()) ||
    account.transport !== values.transport ||
    account.srtp !== values.srtp ||
    account.username !== values.username.trim() ||
    account.domain !== values.domain.trim() ||
    account.authId !== values.authId.trim()
  );
}

export function getAccountBackendFieldErrors(error: unknown): AccountFormErrors {
  const message = String(error);
  const lower = message.toLowerCase();
  const prefixError = getDialingPrefixBackendError(error);
  if (prefixError) return { dialingPrefix: prefixError };

  const mappings: Array<[string, AccountFormField]> = [
    ["account label", "label"],
    ["sip server", "server"],
    ["sip port", "port"],
    ["sip username", "username"],
    ["sip domain", "domain"],
    ["sip auth id", "authId"],
    ["password", "password"],
    ["display name", "displayName"],
    ["registration refresh", "registerRefresh"],
    ["keep-alive", "keepAlive"],
  ];
  const match = mappings.find(([needle]) => lower.includes(needle));
  return match ? { [match[1]]: message } : {};
}

export function firstAccountFormErrorField(errors: AccountFormErrors): AccountFormField | null {
  return ACCOUNT_FORM_FIELD_ORDER.find((field) => errors[field]) ?? null;
}

export function accountFormsEqual(left: AccountFormValues, right: AccountFormValues): boolean {
  return JSON.stringify(left) === JSON.stringify(right);
}
