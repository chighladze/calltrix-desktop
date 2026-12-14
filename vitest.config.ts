import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    environment: "node",
    include: ["src/**/*.test.{ts,tsx}"],
    coverage: {
      provider: "v8",
      reporter: ["text", "lcov"],
      reportsDirectory: "coverage",
      include: [
        "src/store/appStore.ts",
        "src/utils/api.ts",
        "src/utils/answerHotkey.ts",
        "src/utils/audioMonitoring.ts",
        "src/utils/callQuality.ts",
        "src/utils/microphoneVolume.ts",
        "src/hooks/useMyDay.ts",
        "src/utils/myDay.ts",
        "src/utils/volumePersistence.ts",
      ],
      exclude: [
        "dist/**",
        "src-tauri/**",
        "**/target/**",
        "**/*.config.*",
        "src/main.tsx",
        "src/App.tsx",
      ],
      thresholds: {
        lines: 20,
        functions: 20,
        branches: 20,
        statements: 20,
      },
    },
  },
});
