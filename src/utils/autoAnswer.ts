import type { AutoAnswerMode } from "../types";

export function isAutoAnswerEnabled(mode: AutoAnswerMode | null | undefined): boolean {
  return mode === "always";
}

export function nextAutoAnswerMode(mode: AutoAnswerMode | null | undefined): AutoAnswerMode {
  return mode === "always" ? "off" : "always";
}
