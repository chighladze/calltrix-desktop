import { describe, expect, it } from "vitest";
import mainCapability from "../../src-tauri/capabilities/default.json";
import notesCapability from "../../src-tauri/capabilities/notes.json";

describe("Notes window capability", () => {
  it("keeps window destruction behind the label-scoped Rust command", () => {
    expect(notesCapability.windows).toEqual(["notes"]);
    expect(notesCapability.permissions).toContain("core:event:allow-listen");
    expect(notesCapability.permissions).not.toContain(
      "core:window:allow-destroy",
    );
    expect(mainCapability.windows).toEqual(["main"]);
    expect(mainCapability.permissions).not.toContain(
      "core:window:allow-destroy",
    );
  });
});
