import type { CallQualityDiagnostics } from "../types";

export interface CallQualitySummary {
  label: string;
  title: string;
  className: string;
}

export interface CallQualityWindow {
  elapsedSeconds: number;
  receivedPackets: number;
  rtpRxWrongPayloads: number;
  rtpRxInvalidPayloadSizes: number;
  rtpInputOverruns: number;
  rtpInputLatencyDrops: number;
  rtpInputStarvationFrames: number;
  rtpInputLimiterHits: number;
  rtpInputProcessedSamples: number;
  rtpSendLateFrames: number;
  rtpTxWouldBlock: number;
  rtpTxErrors: number;
  rtpOutputUnderruns: number;
  jbPacketsLost: number;
  jbPacketsLate: number;
  jbUnderruns: number;
  jbNetworkGapFrames: number;
  jbPlcGenerated: number;
  jbEmptyFrames: number;
  jbRebufferEvents: number;
  jbCapacityDiscards: number;
}

const neutralClass =
  "border-white/10 bg-surface-900/70 text-surface-300 hover:bg-surface-800/80 hover:text-white";
const warningClass =
  "border-warning-500/40 bg-warning-500/15 text-warning-200 hover:bg-warning-500/25";
const dangerClass =
  "border-danger-500/50 bg-danger-500/15 text-danger-200 hover:bg-danger-500/25";
const successClass =
  "border-success-500/40 bg-success-500/15 text-success-200 hover:bg-success-500/25";

export function summarizeCallQuality(
  diagnostics: CallQualityDiagnostics | null,
  recent?: CallQualityWindow,
): CallQualitySummary {
  if (!diagnostics) {
    return {
      label: "Quality",
      title: "Waiting for RTP diagnostics",
      className: neutralClass,
    };
  }

  if (!diagnostics.hasRemoteAddr) {
    return {
      label: "No RTP",
      title: "Remote RTP address is not available",
      className: warningClass,
    };
  }

  if (!diagnostics.rtpTxExpected && !diagnostics.rtpRxExpected) {
    return {
      label: "Paused",
      title: "RTP media is inactive by negotiation or local hold",
      className: neutralClass,
    };
  }

  if (
    diagnostics.rtpTxExpected &&
    diagnostics.durationSecs > 3 &&
    diagnostics.rtpTxPackets === 0
  ) {
    return {
      label: "No TX",
      title: "No outgoing RTP packets have been sent",
      className: dangerClass,
    };
  }

  const receivePath = recent ?? diagnostics;
  if (
    diagnostics.rtpRxExpected &&
    (receivePath.rtpRxWrongPayloads > 0 ||
      receivePath.rtpRxInvalidPayloadSizes > 0)
  ) {
    return {
      label: "RTP RX",
      title: "Remote RTP audio does not match the negotiated codec or 20 ms frame size",
      className: warningClass,
    };
  }

  if (
    diagnostics.rtpRxExpected &&
    diagnostics.durationSecs > 3 &&
    diagnostics.recvPackets === 0
  ) {
    return {
      label: "No RX",
      title: "No incoming RTP packets have been received",
      className: dangerClass,
    };
  }

  const uplink = recent ?? diagnostics;
  const uplinkSendTimingDegraded = recent
    ? recent.rtpSendLateFrames > Math.max(2, recent.elapsedSeconds / 2)
    : diagnostics.rtpSendLateFrames > 10;
  if (
    diagnostics.rtpTxExpected &&
    (
    uplink.rtpTxErrors > 0 ||
    uplink.rtpTxWouldBlock > 0 ||
    uplink.rtpInputOverruns > 0 ||
    uplink.rtpInputLatencyDrops > 0 ||
    uplink.rtpInputStarvationFrames > 0 ||
    uplinkSendTimingDegraded)
  ) {
    return {
      label: "Uplink",
      title: "Outgoing audio diagnostics show capture or RTP send degradation",
      className: warningClass,
    };
  }

  if (diagnostics.rtpTxExpected && uplinkLevelIsTooHot(diagnostics, recent)) {
    return {
      label: "Mic gain",
      title: "Microphone gain is close to clipping; reduce the level or disable Boost",
      className: warningClass,
    };
  }

  const downlinkDegraded = diagnostics.rtpRxExpected && (recent
    ? recentWindowShowsDownlinkDegradation(recent)
    : diagnostics.rtpOutputUnderruns > 20 ||
      diagnostics.jbUnderruns > 10 ||
      diagnostics.jbPacketsLost > 5 ||
      diagnostics.jbPacketsLate > 5 ||
      diagnostics.jbNetworkGapFrames > 5 ||
      diagnostics.jbEmptyFrames > 10 ||
      diagnostics.jbRebufferEvents > 0 ||
      diagnostics.jbCapacityDiscards > 0);

  if (downlinkDegraded) {
    return {
      label: "Jitter",
      title: "RTP diagnostics show packet loss, late packets, or audio underruns",
      className: warningClass,
    };
  }

  return {
    label: "RTP OK",
    title: "RTP diagnostics look healthy",
    className: successClass,
  };
}

export function deriveCallQualityWindow(
  previous: CallQualityDiagnostics,
  current: CallQualityDiagnostics,
): CallQualityWindow {
  return {
    elapsedSeconds: Math.max(1, counterDelta(current.durationSecs, previous.durationSecs)),
    receivedPackets: counterDelta(current.recvPackets, previous.recvPackets),
    rtpRxWrongPayloads: counterDelta(
      current.rtpRxWrongPayloads,
      previous.rtpRxWrongPayloads,
    ),
    rtpRxInvalidPayloadSizes: counterDelta(
      current.rtpRxInvalidPayloadSizes,
      previous.rtpRxInvalidPayloadSizes,
    ),
    rtpInputOverruns: counterDelta(
      current.rtpInputOverruns,
      previous.rtpInputOverruns,
    ),
    rtpInputLatencyDrops: counterDelta(
      current.rtpInputLatencyDrops,
      previous.rtpInputLatencyDrops,
    ),
    rtpInputStarvationFrames: counterDelta(
      current.rtpInputStarvationFrames,
      previous.rtpInputStarvationFrames,
    ),
    rtpInputLimiterHits: counterDelta(
      current.rtpInputLimiterHits,
      previous.rtpInputLimiterHits,
    ),
    rtpInputProcessedSamples: counterDelta(
      current.rtpInputProcessedSamples,
      previous.rtpInputProcessedSamples,
    ),
    rtpSendLateFrames: counterDelta(
      current.rtpSendLateFrames,
      previous.rtpSendLateFrames,
    ),
    rtpTxWouldBlock: counterDelta(
      current.rtpTxWouldBlock,
      previous.rtpTxWouldBlock,
    ),
    rtpTxErrors: counterDelta(current.rtpTxErrors, previous.rtpTxErrors),
    rtpOutputUnderruns: counterDelta(
      current.rtpOutputUnderruns,
      previous.rtpOutputUnderruns,
    ),
    jbPacketsLost: counterDelta(current.jbPacketsLost, previous.jbPacketsLost),
    jbPacketsLate: counterDelta(current.jbPacketsLate, previous.jbPacketsLate),
    jbUnderruns: counterDelta(current.jbUnderruns, previous.jbUnderruns),
    jbNetworkGapFrames: counterDelta(
      current.jbNetworkGapFrames,
      previous.jbNetworkGapFrames,
    ),
    jbPlcGenerated: counterDelta(
      current.jbPlcGenerated,
      previous.jbPlcGenerated,
    ),
    jbEmptyFrames: counterDelta(current.jbEmptyFrames, previous.jbEmptyFrames),
    jbRebufferEvents: counterDelta(
      current.jbRebufferEvents,
      previous.jbRebufferEvents,
    ),
    jbCapacityDiscards: counterDelta(
      current.jbCapacityDiscards,
      previous.jbCapacityDiscards,
    ),
  };
}

function uplinkLevelIsTooHot(
  diagnostics: CallQualityDiagnostics,
  recent?: CallQualityWindow,
): boolean {
  const sustainedHotLevel =
    diagnostics.rtpUplinkRmsDbfs !== null &&
    diagnostics.rtpUplinkPeakDbfs !== null &&
    diagnostics.rtpUplinkRmsDbfs > -15 &&
    diagnostics.rtpUplinkPeakDbfs > -1.5;
  const limiterRatio = recent && recent.rtpInputProcessedSamples >= 800
    ? recent.rtpInputLimiterHits / recent.rtpInputProcessedSamples
    : diagnostics.rtpInputProcessedSamples >= 8_000
      ? diagnostics.rtpInputLimiterHits / diagnostics.rtpInputProcessedSamples
      : 0;

  return sustainedHotLevel || limiterRatio > 0.02;
}

function recentWindowShowsDownlinkDegradation(window: CallQualityWindow): boolean {
  const confirmedGaps = Math.max(
    window.jbNetworkGapFrames,
    window.jbPacketsLost,
  );
  const expectedPackets = window.receivedPackets + confirmedGaps;
  const lostPercent = expectedPackets > 0
    ? (confirmedGaps / expectedPackets) * 100
    : 0;
  const latePercent = window.receivedPackets > 0
    ? (window.jbPacketsLate / window.receivedPackets) * 100
    : 0;

  return (
    window.rtpOutputUnderruns > Math.max(2, window.elapsedSeconds) ||
    window.jbUnderruns > Math.max(1, window.elapsedSeconds / 2) ||
    window.jbEmptyFrames > Math.max(2, window.elapsedSeconds / 2) ||
    window.jbRebufferEvents > 0 ||
    window.jbCapacityDiscards > 0 ||
    (confirmedGaps >= 2 && lostPercent > 1) ||
    (window.jbPacketsLate >= 2 && latePercent > 1)
  );
}

function counterDelta(current: number, previous: number): number {
  return current >= previous ? current - previous : current;
}

export function formatDbfs(value: number | null): string {
  return value === null ? "—" : `${value.toFixed(1)} dBFS`;
}

/** Convert G.711's 8 kHz RTP clock ticks to display milliseconds. */
export function formatRtpJitterMs(currentTicks: number, peakTicks: number): string {
  return `${(currentTicks / 8).toFixed(1)} / ${(peakTicks / 8).toFixed(1)} ms`;
}

export function formatLimiterActivity(hits: number, processedSamples: number): string {
  const percent = processedSamples > 0 ? (hits / processedSamples) * 100 : 0;
  return `${hits} (${percent.toFixed(2)}%)`;
}
