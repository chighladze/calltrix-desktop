import { describe, expect, it } from "vitest";

import type { CallQualityDiagnostics } from "../types";
import {
  deriveCallQualityWindow,
  formatDbfs,
  formatLimiterActivity,
  formatRtpJitterMs,
  summarizeCallQuality,
} from "./callQuality";

function diagnostics(
  overrides: Partial<CallQualityDiagnostics> = {},
): CallQualityDiagnostics {
  return {
    callId: 1,
    state: "connected",
    codec: "PCMA",
    durationSecs: 10,
    localPort: 40000,
    hasRemoteAddr: true,
    isMuted: false,
    isOnHold: false,
    rtpTxExpected: true,
    rtpRxExpected: true,
    recvPackets: 500,
    rtpRxWrongPayloads: 0,
    rtpRxInvalidPayloadSizes: 0,
    rtpInputOverruns: 0,
    rtpInputLatencyDrops: 0,
    rtpInputStarvationFrames: 0,
    rtpInputStarvationSamples: 0,
    rtpInputDriftExpandedFrames: 0,
    rtpInputDriftCompressedFrames: 0,
    rtpInputQueueDepthSamples: 160,
    rtpInputLimiterHits: 0,
    rtpInputProcessedSamples: 80_000,
    rtpUplinkRmsDbfs: -20,
    rtpUplinkPeakDbfs: -5,
    rtpSendLateFrames: 0,
    rtpTxPackets: 500,
    rtpTxWouldBlock: 0,
    rtpTxErrors: 0,
    rtpOutputUnderruns: 0,
    rtpRemoteSourceChanges: 1,
    jbPacketsReceived: 500,
    jbPacketsPlayed: 497,
    jbPacketsLost: 0,
    jbPacketsLate: 0,
    jbPacketsDuplicate: 0,
    jbUnderruns: 0,
    jbCurrentDepth: 3,
    jbPacketsAccepted: 500,
    jbTargetDepth: 3,
    jbNetworkGapFrames: 0,
    jbPlcGenerated: 0,
    jbEmptyFrames: 0,
    jbPrefetchFrames: 3,
    jbRebufferEvents: 0,
    jbRebufferFrames: 0,
    jbCapacityDiscards: 0,
    jbIntentionalDiscards: 0,
    jbStreamResets: 0,
    jbManualResets: 0,
    jbSsrcSwitches: 0,
    jbInterarrivalJitterTicks: 24,
    jbInterarrivalJitterPeakTicks: 56,
    ...overrides,
  };
}

describe("call quality", () => {
  it("distinguishes missing and healthy RTP directions", () => {
    expect(summarizeCallQuality(null).label).toBe("Quality");
    expect(summarizeCallQuality(diagnostics({ hasRemoteAddr: false })).label).toBe("No RTP");
    expect(summarizeCallQuality(diagnostics({ rtpTxPackets: 0 })).label).toBe("No TX");
    expect(summarizeCallQuality(diagnostics({ durationSecs: 3, rtpTxPackets: 0 })).label).toBe("RTP OK");
    expect(summarizeCallQuality(diagnostics({ recvPackets: 0 })).label).toBe("No RX");
    expect(summarizeCallQuality(diagnostics()).label).toBe("RTP OK");
  });

  it("does not report missing media for SDP-disabled RTP directions", () => {
    const remoteSendOnly = diagnostics({
      rtpTxExpected: false,
      rtpRxExpected: true,
      rtpTxPackets: 0,
    });
    expect(summarizeCallQuality(remoteSendOnly).label).toBe("RTP OK");

    const remoteReceiveOnly = diagnostics({
      rtpTxExpected: true,
      rtpRxExpected: false,
      recvPackets: 0,
    });
    expect(summarizeCallQuality(remoteReceiveOnly).label).toBe("RTP OK");

    const inactive = diagnostics({
      rtpTxExpected: false,
      rtpRxExpected: false,
      rtpTxPackets: 0,
      recvPackets: 0,
    });
    expect(summarizeCallQuality(inactive).label).toBe("Paused");
  });

  it("ignores stale path counters while that RTP direction is disabled", () => {
    expect(summarizeCallQuality(diagnostics({
      rtpTxExpected: false,
      rtpTxPackets: 0,
      rtpTxErrors: 4,
      rtpUplinkRmsDbfs: -10,
      rtpUplinkPeakDbfs: -0.1,
    })).label).toBe("RTP OK");

    expect(summarizeCallQuality(diagnostics({
      rtpRxExpected: false,
      recvPackets: 0,
      rtpRxWrongPayloads: 3,
      jbPacketsLost: 10,
    })).label).toBe("RTP OK");
  });

  it("reports uplink and downlink degradation separately", () => {
    expect(summarizeCallQuality(diagnostics({ rtpTxErrors: 1 })).label).toBe("Uplink");
    expect(summarizeCallQuality(diagnostics({ rtpTxWouldBlock: 1 })).label).toBe("Uplink");
    expect(summarizeCallQuality(diagnostics({ rtpInputOverruns: 1 })).label).toBe("Uplink");
    expect(summarizeCallQuality(diagnostics({ rtpInputLatencyDrops: 1 })).label).toBe("Uplink");
    expect(summarizeCallQuality(diagnostics({ rtpSendLateFrames: 11 })).label).toBe("Uplink");
    expect(summarizeCallQuality(diagnostics({
      rtpInputStarvationFrames: 1,
      rtpInputStarvationSamples: 2,
    })).label).toBe("Uplink");
    expect(summarizeCallQuality(diagnostics({ jbPacketsLost: 6 })).label).toBe("Jitter");
    expect(summarizeCallQuality(diagnostics({ jbRebufferEvents: 1 })).label).toBe("Jitter");
    expect(summarizeCallQuality(diagnostics({ jbCapacityDiscards: 1 })).label).toBe("Jitter");
    expect(summarizeCallQuality(diagnostics({ jbPrefetchFrames: 100 })).label).toBe("RTP OK");
    expect(summarizeCallQuality(diagnostics({ rtpRxWrongPayloads: 1 })).label).toBe("RTP RX");
    expect(
      summarizeCallQuality(
        diagnostics({ recvPackets: 0, rtpRxWrongPayloads: 1 }),
      ).label,
    ).toBe("RTP RX");
    expect(
      summarizeCallQuality(diagnostics({ rtpRxInvalidPayloadSizes: 1 })).label,
    ).toBe("RTP RX");
  });

  it("warns when measured speech is close to clipping", () => {
    expect(
      summarizeCallQuality(
        diagnostics({ rtpUplinkRmsDbfs: -13.4, rtpUplinkPeakDbfs: -0.7 }),
      ).label,
    ).toBe("Mic gain");

    const previous = diagnostics({
      durationSecs: 10,
      rtpInputLimiterHits: 100,
      rtpInputProcessedSamples: 80_000,
    });
    const current = diagnostics({
      durationSecs: 12,
      rtpInputLimiterHits: 500,
      rtpInputProcessedSamples: 96_000,
    });
    expect(
      summarizeCallQuality(current, deriveCallQualityWindow(previous, current)).label,
    ).toBe("Mic gain");
  });

  it("uses recent counter deltas instead of permanently warning on lifetime totals", () => {
    const previous = diagnostics({
      durationSecs: 100,
      recvPackets: 5_000,
      jbPacketsLost: 50,
      jbPacketsLate: 20,
      jbUnderruns: 50,
    });
    const healthyCurrent = diagnostics({
      durationSecs: 102,
      recvPackets: 5_100,
      jbPacketsLost: 50,
      jbPacketsLate: 20,
      jbUnderruns: 50,
    });
    const degradedCurrent = diagnostics({
      durationSecs: 102,
      recvPackets: 5_098,
      jbPacketsLost: 52,
      jbPacketsLate: 22,
      jbUnderruns: 52,
    });

    expect(
      summarizeCallQuality(
        healthyCurrent,
        deriveCallQualityWindow(previous, healthyCurrent),
      ).label,
    ).toBe("RTP OK");
    expect(
      summarizeCallQuality(
        degradedCurrent,
        deriveCallQualityWindow(previous, degradedCurrent),
      ).label,
    ).toBe("Jitter");
  });

  it("treats reset counters as a new monotonically increasing window", () => {
    const previous = diagnostics({
      durationSecs: 30,
      recvPackets: 1_500,
      rtpTxErrors: 4,
    });
    const restarted = diagnostics({
      durationSecs: 1,
      recvPackets: 20,
      rtpTxErrors: 1,
    });

    const window = deriveCallQualityWindow(previous, restarted);
    expect(window.elapsedSeconds).toBe(1);
    expect(window.receivedPackets).toBe(20);
    expect(window.rtpTxErrors).toBe(1);
  });

  it("formats finite dBFS and limiter activity", () => {
    expect(formatDbfs(-19.54)).toBe("-19.5 dBFS");
    expect(formatDbfs(null)).toBe("—");
    expect(formatLimiterActivity(25, 10_000)).toBe("25 (0.25%)");
    expect(formatLimiterActivity(0, 0)).toBe("0 (0.00%)");
  });

  it("formats 8 kHz RTP jitter ticks as current and peak milliseconds", () => {
    expect(formatRtpJitterMs(20, 80)).toBe("2.5 / 10.0 ms");
    expect(formatRtpJitterMs(0, 0)).toBe("0.0 / 0.0 ms");
  });
});
