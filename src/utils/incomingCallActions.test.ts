import { describe, expect, it } from "vitest";
import { createIncomingActionGate } from "./incomingCallActions";

describe("incoming action gate", () => {
  it("serializes Answer, Decline, and Transfer until the pending action finishes", () => {
    const gate = createIncomingActionGate();

    expect(gate.tryStart("answer")).toBe(true);
    expect(gate.tryStart("decline")).toBe(false);
    expect(gate.tryStart("transfer")).toBe(false);

    gate.finish("decline");
    expect(gate.tryStart("transfer")).toBe(false);

    gate.finish("answer");
    expect(gate.tryStart("transfer")).toBe(true);
  });
});
