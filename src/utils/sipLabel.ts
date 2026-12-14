export const SIP_LABEL_MAX_LENGTH = 18;

export function formatSipLabel(label: string, fallback = "Unnamed Account") {
  const value = (label || fallback).trim();
  if (!value) return "Unnamed Account";
  if (value.length <= SIP_LABEL_MAX_LENGTH) return value;
  return `${value.slice(0, SIP_LABEL_MAX_LENGTH)}…`;
}