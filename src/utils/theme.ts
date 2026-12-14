import type { Theme } from "../types";

export type ResolvedTheme = "dark" | "light" | "rose";

export const THEME_OPTIONS: Array<{ value: Theme; label: string }> = [
  { value: "system", label: "System" },
  { value: "dark", label: "Dark" },
  { value: "rose", label: "Rose Gray" },
  { value: "light", label: "Light" },
];

const THEME_CLASSES = ["theme-dark", "theme-light", "theme-rose"] as const;

export function resolveTheme(theme: Theme | undefined, prefersDark: boolean): ResolvedTheme {
  if (theme === "light") {
    return "light";
  }
  if (theme === "dark") {
    return "dark";
  }
  if (theme === "rose") {
    return "rose";
  }
  return prefersDark ? "dark" : "light";
}

export function applyTheme(theme: Theme | undefined, prefersDark: boolean): ResolvedTheme {
  const resolvedTheme = resolveTheme(theme, prefersDark);
  const root = document.documentElement;

  root.classList.remove(...THEME_CLASSES);
  root.classList.add(`theme-${resolvedTheme}`);
  root.dataset.theme = resolvedTheme;
  root.dataset.themePreference = theme ?? "system";
  root.style.colorScheme = resolvedTheme === "light" ? "light" : "dark";

  return resolvedTheme;
}
