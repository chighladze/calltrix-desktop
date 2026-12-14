import { useEffect, useState } from "react";
import { useAppStore } from "../store/appStore";
import type { Theme } from "../types";
import { notesApi, settingsApi } from "../utils/api";
import { applyTheme } from "../utils/theme";

const SYSTEM_THEME_QUERY = "(prefers-color-scheme: dark)";

function getSystemThemeQuery(): MediaQueryList | null {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return null;
  }
  return window.matchMedia(SYSTEM_THEME_QUERY);
}

function syncTheme(theme: Theme | undefined, mediaQuery: MediaQueryList | null) {
  applyTheme(theme ?? "system", mediaQuery?.matches ?? true);
}

export function useAppTheme() {
  const settings = useAppStore((state) => state.settings);
  const setSettings = useAppStore((state) => state.setSettings);
  const isNotesWindow = typeof window !== "undefined" && window.location.hash.startsWith("#/notes");
  const [notesTheme, setNotesTheme] = useState<Theme | undefined>(undefined);
  const theme = isNotesWindow ? (notesTheme ?? "system") : (settings?.theme ?? "system");

  useEffect(() => {
    let cancelled = false;

    if (isNotesWindow) {
      let requestSequence = 0;
      const refreshNotesTheme = () => {
        const sequence = ++requestSequence;
        notesApi
          .getTheme()
          .then((loadedTheme) => {
            if (!cancelled && sequence === requestSequence) {
              setNotesTheme(loadedTheme);
            }
          })
          .catch(() => {
            // Keep the last applied theme; system remains the initial fallback.
          });
      };
      const refreshVisibleNotesTheme = () => {
        if (document.visibilityState === "visible") refreshNotesTheme();
      };

      refreshNotesTheme();
      window.addEventListener("focus", refreshNotesTheme);
      document.addEventListener("visibilitychange", refreshVisibleNotesTheme);
      return () => {
        cancelled = true;
        requestSequence += 1;
        window.removeEventListener("focus", refreshNotesTheme);
        document.removeEventListener("visibilitychange", refreshVisibleNotesTheme);
      };
    }

    if (settings) {
      return () => {
        cancelled = true;
      };
    }

    settingsApi
      .get()
      .then((loadedSettings) => {
        if (!cancelled) {
          setSettings(loadedSettings);
        }
      })
      .catch((err) => {
        console.error("Failed to load theme settings:", err);
      });

    return () => {
      cancelled = true;
    };
  }, [isNotesWindow, settings, setSettings]);

  useEffect(() => {
    const mediaQuery = getSystemThemeQuery();
    syncTheme(theme, mediaQuery);

    if (!mediaQuery || theme !== "system") {
      return undefined;
    }

    const handleSystemThemeChange = () => syncTheme(theme, mediaQuery);
    mediaQuery.addEventListener("change", handleSystemThemeChange);

    return () => {
      mediaQuery.removeEventListener("change", handleSystemThemeChange);
    };
  }, [theme]);
}
