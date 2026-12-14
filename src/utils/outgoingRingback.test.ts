import { describe, expect, it, vi } from "vitest";
import type { ActiveCall } from "../types";
import { OutgoingRingbackController } from "./outgoingRingback";

type RingbackCall = Pick<ActiveCall, "callId" | "direction" | "state">;

function outgoing(callId: number, state: ActiveCall["state"]): RingbackCall {
  return { callId, direction: "outgoing", state };
}

describe("OutgoingRingbackController", () => {
  it("plays through ringing and SDP-only early state until remote media starts", () => {
    const start = vi.fn();
    const stop = vi.fn();
    const controller = new OutgoingRingbackController(start, stop);

    controller.updateCall(outgoing(1, "ringing"));
    controller.updateCall(outgoing(1, "early"));

    expect(start).toHaveBeenCalledTimes(1);
    expect(stop).not.toHaveBeenCalled();

    controller.markRemoteMediaStarted(1);
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("does not start after remote media beats the early-state event", () => {
    const start = vi.fn();
    const stop = vi.fn();
    const controller = new OutgoingRingbackController(start, stop);

    controller.markRemoteMediaStarted(2);
    controller.updateCall(outgoing(2, "early"));

    expect(start).not.toHaveBeenCalled();
    expect(stop).not.toHaveBeenCalled();
  });

  it("keeps shared playback active while another outgoing call is waiting", () => {
    const start = vi.fn();
    const stop = vi.fn();
    const controller = new OutgoingRingbackController(start, stop);

    controller.syncCalls([
      outgoing(3, "ringing"),
      outgoing(4, "early"),
    ]);
    controller.markRemoteMediaStarted(3);

    expect(start).toHaveBeenCalledTimes(1);
    expect(stop).not.toHaveBeenCalled();

    controller.updateCall(outgoing(4, "connected"));
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("stops and forgets calls that disappear from backend snapshots", () => {
    const start = vi.fn();
    const stop = vi.fn();
    const controller = new OutgoingRingbackController(start, stop);

    controller.syncCalls([outgoing(5, "ringing")]);
    controller.syncCalls([]);
    controller.syncCalls([outgoing(5, "ringing")]);

    expect(start).toHaveBeenCalledTimes(2);
    expect(stop).toHaveBeenCalledTimes(1);
  });
});
