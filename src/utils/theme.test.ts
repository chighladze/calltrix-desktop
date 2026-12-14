import { describe, expect, it } from "vitest";

import { resolveTheme } from "./theme";

describe("theme resolution", () => {
  it("uses explicit theme choices before the system preference", () => {
    expect(resolveTheme("dark", false)).toBe("dark");
    expect(resolveTheme("light", true)).toBe("light");
    expect(resolveTheme("rose", false)).toBe("rose");
  });

  it("resolves system and missing preferences from the OS preference", () => {
    expect(resolveTheme("system", true)).toBe("dark");
    expect(resolveTheme("system", false)).toBe("light");
    expect(resolveTheme(undefined, true)).toBe("dark");
    expect(resolveTheme(undefined, false)).toBe("light");
  });
});
