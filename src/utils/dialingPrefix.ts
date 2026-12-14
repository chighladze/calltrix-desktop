export const MAX_DIALING_PREFIX_CHARACTERS = 16;
export const MAX_DIALING_PREFIX_INPUT_CHARACTERS = 64;

export const DIALING_PREFIX_LENGTH_ERROR =
  "Dialing prefix must be 16 characters or fewer.";
export const DIALING_PREFIX_CHARACTERS_ERROR =
  "Dialing prefix may contain digits, *, and #; + is allowed only at the beginning of a numeric prefix.";

export function normalizeDialingPrefix(value: string): string {
  return value.trim();
}

export function normalizeDialingPrefixField<
  T extends { dialingPrefix: string },
>(value: T): T {
  return {
    ...value,
    dialingPrefix: normalizeDialingPrefix(value.dialingPrefix),
  };
}

export function getDialingPrefixValidationError(value: string): string | null {
  const normalized = normalizeDialingPrefix(value);
  if (normalized.length > MAX_DIALING_PREFIX_CHARACTERS) {
    return DIALING_PREFIX_LENGTH_ERROR;
  }
  if (!/^(?:\+\d*|[0-9*#]*)$/.test(normalized)) {
    return DIALING_PREFIX_CHARACTERS_ERROR;
  }
  return null;
}

export function getDialingPrefixBackendError(error: unknown): string | null {
  const message = String(error ?? "").toLowerCase();
  if (message.includes("dialing prefix is too long")) {
    return DIALING_PREFIX_LENGTH_ERROR;
  }
  if (message.includes("dialing prefix contains unsupported characters")) {
    return DIALING_PREFIX_CHARACTERS_ERROR;
  }
  return null;
}
