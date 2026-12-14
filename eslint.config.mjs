import js from "@eslint/js";
import tsPlugin from "@typescript-eslint/eslint-plugin";
import tsParser from "@typescript-eslint/parser";
import { defineConfig } from "eslint/config";
import reactHooks from "eslint-plugin-react-hooks";
import reactRefresh from "eslint-plugin-react-refresh";
import globals from "globals";

export default defineConfig({
  files: ["**/*.{ts,tsx}"],
  extends: [js.configs.recommended, tsPlugin.configs["flat/recommended"]],
  languageOptions: {
    parser: tsParser,
    globals: { ...globals.browser, ...globals.node },
  },
  plugins: {
    "react-hooks": reactHooks,
    "react-refresh": reactRefresh,
  },
  rules: {
    ...reactHooks.configs.recommended.rules,
    "react-refresh/only-export-components": "warn",
    "@typescript-eslint/no-explicit-any": "warn",
  },
});
