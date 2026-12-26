import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { ActiveCall } from "../types";
import { ActiveCallView } from "./ActiveCallView";

function callInState(state: ActiveCall["state"]): ActiveCall {
  return {
    id: "test-call",
    callId: 1001,
    remoteUri: "sip:1001@example.invalid",
    remoteName: "",
    remoteNumber: "1001",
    direction: "outgoing",
    state,
    startedAt: "2026-01-01T00:00:00.000Z",
    connectedAt: state === "connected" ? "2026-01-01T00:00:01.000Z" : null,
    durationSecs: 0,
    isMuted: false,
    isOnHold: false,
    isRecording: false,
    isEncrypted: false,
    inConference: false,
    localVideoEnabled: false,
    remoteOfferedVideo: false,
    videoNegotiated: false,
    videoCodec: null,
    accountId: "test-account",
  };
}

describe("ActiveCallView dialing controls", () => {
  it.each(["dialing", "connected", "onHold"] as const)(
    "shows the alpha's actual media protection while %s even with a stale encryption flag",
    (state) => {
      const call = { ...callInState(state), isEncrypted: true };
      const markup = renderToStaticMarkup(createElement(ActiveCallView, { call }));
      expect(markup).toContain(">Unencrypted</span>");
      expect(markup).not.toContain("Encrypted");
    },
  );

  it("removes the call protection label after disconnect", () => {
    const markup = renderToStaticMarkup(
      createElement(ActiveCallView, { call: callInState("disconnected") }),
    );
    expect(markup).not.toContain("Unencrypted");
  });

  it("keeps supported dialing controls and a visibly labelled End action", () => {
    const markup = renderToStaticMarkup(
      createElement(ActiveCallView, { call: callInState("dialing") }),
    );

    expect(markup).toContain(">Dialing...</p>");
    expect(markup).not.toContain(">Video</span>");
    expect(markup).not.toContain(">Conf</span>");
    expect(markup).toContain(">End</span>");
    expect(markup).toContain("overflow-y-auto");
    expect(markup).toContain(">Hold</span>");
    expect(markup).toContain(">DTMF</span>");
    expect(markup).toContain(">Transfer</span>");
    expect(markup).toContain("active-call-view");
    expect(markup).toContain("active-call-avatar");
    expect(markup).toContain("active-call-actions");
    expect(markup).toContain("active-call-hangup-button");
    expect(markup).toContain('aria-label="Audio levels"');
    expect(markup).toContain(
      'aria-label="Create a note linked to this call"',
    );
    expect(markup).not.toContain(">Audio Levels</span>");
    expect(markup).not.toContain(">Note</span>");
    expect(markup).toContain('class="grid w-full grid-cols-3 gap-3"');
    expect(markup).toMatch(
      /<button[^>]*disabled=""[^>]*aria-label="Hold"/,
    );
    expect(markup).toMatch(
      /<button[^>]*disabled=""[^>]*aria-label="DTMF"/,
    );
    expect(markup).not.toContain('aria-label="Video: Not available in this release"');
    expect(markup).toMatch(
      /<button[^>]*disabled=""[^>]*aria-label="Transfer"/,
    );
  });

  it("keeps call utilities icon-only after the call connects", () => {
    const markup = renderToStaticMarkup(
      createElement(ActiveCallView, { call: callInState("connected") }),
    );

    expect(markup).toContain(
      'aria-label="Create a note linked to this call"',
    );
    expect(markup).toContain('aria-label="Audio levels"');
    expect(markup).toContain('aria-label="RTP quality and jitter:');
    expect(markup).not.toContain(">Note</span>");
    expect(markup).not.toContain(">Audio Levels</span>");
    const transferButton = markup.match(
      /<button[^>]*aria-label="Transfer"[^>]*>/,
    )?.[0];
    expect(transferButton).toBeDefined();
    expect(transferButton).not.toContain("disabled");
  });
});
