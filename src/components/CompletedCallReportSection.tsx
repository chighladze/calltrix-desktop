import { ChevronDown, Download } from "lucide-react";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import type {
  AnswerAckStatus, CallActionSource, CallEndReason, CallMediaIssue, CallProgressStage,
  CallRtpCounters, CallRtpPhases, CallRtpStartup, CompletedCallReport,
} from "../types";
import { callApi } from "../utils/api";
import { AUDIO_ISSUE_LABELS } from "../utils/audioDeviceStatus";

const endLabels: Record<CallEndReason, string> = {
  localHangup: "Ended in this client",
  localDecline: "Declined in this client",
  remoteBye: "Received a SIP hangup (BYE)",
  remoteCancel: "Received a SIP cancellation (CANCEL)",
  localRedirect: "Sent a redirect for the incoming call",
  setupTimeout: "Call setup timed out",
  sipFailure: "SIP request failed",
  mediaFailure: "Media processing failed",
  transportFailure: "Could not send a SIP message",
  signalingTimeout: "SIP transaction timed out",
  transfer: "Call transferred",
  unknown: "End reason unavailable",
};

const ackLabels: Record<AnswerAckStatus, string> = {
  notExpected: "Not expected",
  unconfirmed: "Not observed before the call ended",
  received: "Received",
  timedOut: "Not observed within 32 seconds",
  receivedLate: "Received after 32 seconds",
};

const sourceLabels: Record<CallActionSource, string> = {
  mainWindow: "Main window",
  incomingWindow: "Incoming call window",
  hotkey: "Answer hotkey",
  autoAnswer: "Auto-answer",
  remotePeer: "Remote SIP peer",
  application: "Calltrix (automatic)",
};

const stageLabels: Record<CallProgressStage, string> = {
  setup: "Call setup started",
  proceeding: "Provisional SIP response received",
  ringing: "Ringing",
  earlyMedia: "Early audio negotiated",
  answering: "Answer in progress",
  mediaReady: "Audio ready for answer",
  connected: "Connected",
  answerAcknowledged: "Answer acknowledged (SIP ACK)",
};

function utcTime(value: string) {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "Unavailable" : date.toISOString().replace("T", " ").replace("Z", " UTC");
}

function offset(ms: number) {
  return `+${Math.round(ms / 100) / 10}s`;
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-surface-400">{label}</dt>
      <dd className="min-w-0 break-words text-right text-surface-200 [overflow-wrap:anywhere]">{children}</dd>
    </>
  );
}

function RtpPhaseRow({ label, counters, empty }: { label: string; counters: CallRtpCounters | null; empty: string }) {
  return (
    <tr className="border-t border-white/10 align-top">
      <th scope="row" className="py-1 pr-2 text-left font-normal">{label}</th>
      {counters ? (
        <>
          <td>{counters.rxPackets}</td><td>{counters.txPackets}</td><td>{counters.networkGapFrames}</td>
        </>
      ) : <td colSpan={3} className="text-surface-400">{empty}</td>}
    </tr>
  );
}

function RtpPhaseTable({ phases, connected }: { phases: CallRtpPhases; connected: boolean }) {
  return (
    <table className="w-full table-fixed text-right tabular-nums [overflow-wrap:anywhere]">
      <caption className="pb-1 text-left font-semibold text-white">RTP by call phase</caption>
      <thead className="text-surface-400">
        <tr>
          <th scope="col" className="w-1/3 text-left font-normal">Phase</th>
          <th scope="col" className="font-normal">Received packets</th>
          <th scope="col" className="font-normal">Sent packets</th>
          <th scope="col" className="font-normal">Missing frames</th>
        </tr>
      </thead>
      <tbody>
        <RtpPhaseRow label="Before answer" counters={phases.beforeAnswer} empty="No measurements" />
        <RtpPhaseRow label="After answer" counters={phases.afterAnswer} empty={connected ? "No measurements" : "Call did not connect"} />
      </tbody>
    </table>
  );
}

function duration(ms: number) {
  return ms < 1000 ? `${ms} ms` : `${ms / 1000} s`;
}

function RtpStartupTable({ startup }: { startup: CallRtpStartup }) {
  const firstPacket = (ms: number | null) => ms === null ? "Not observed" : `${ms} ms`;
  const windowLabel = startup.connectedDurationMs < 3000
    ? `Packets in ${duration(startup.connectedDurationMs)}`
    : "Packets in first 3 s";
  return (
    <table className="w-full table-fixed text-right tabular-nums [overflow-wrap:anywhere]">
      <caption className="pb-1 text-left font-semibold text-white">RTP after answer</caption>
      <thead className="text-surface-400">
        <tr>
          <th scope="col" className="w-2/5 text-left font-normal">Measure</th>
          <th scope="col" className="font-normal">Received</th>
          <th scope="col" className="font-normal">Sent</th>
        </tr>
      </thead>
      <tbody className="align-top">
        <tr className="border-t border-white/10">
          <th scope="row" className="py-1 pr-2 text-left font-normal">At answer</th>
          <td>{startup.rxExpected ? "Expected" : "Not expected"}</td>
          <td>{startup.txExpected ? "Expected" : "Not expected"}</td>
        </tr>
        <tr className="border-t border-white/10">
          <th scope="row" className="py-1 pr-2 text-left font-normal">First packet</th>
          <td>{firstPacket(startup.firstRxMs)}</td>
          <td>{firstPacket(startup.firstTxMs)}</td>
        </tr>
        <tr className="border-t border-white/10">
          <th scope="row" className="py-1 pr-2 text-left font-normal">{windowLabel}</th>
          <td>{startup.rxPacketsFirst3s}</td>
          <td>{startup.txPacketsFirst3s}</td>
        </tr>
      </tbody>
    </table>
  );
}

function MediaSummary({ report }: { report: CompletedCallReport }) {
  const latest = report.media[report.media.length - 1];
  if (!latest) return report.rtpPhases || report.rtpStartup ? null : <p className="text-surface-400">No audio measurements were captured for this call.</p>;

  const lastSeen = new Map<CallMediaIssue, number>();
  for (const sample of report.media) {
    for (const issue of sample.issues) lastSeen.set(issue, sample.elapsedMs);
  }
  return (
    <>
      <h4 className="font-semibold text-white">{latest.finalSample ? "Final audio sample" : "Last available audio sample"} · {offset(latest.elapsedMs)}</h4>
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1">
        {!report.rtpPhases && <Field label="RTP packets (cumulative)">{latest.rxPackets} received · {latest.txPackets} sent</Field>}
        <Field label="Audio callbacks">{latest.inputCallbacks} input · {latest.outputCallbacks} output</Field>
        {!report.rtpPhases && <Field label="Missing frames (cumulative)">{latest.networkGapFrames}</Field>}
      </dl>
      {!latest.rxExpected && <p>Incoming audio was not expected at this sample.</p>}
      {!latest.txExpected && <p>Outgoing audio was not expected at this sample.</p>}
      {latest.held && <p>Call was on hold at this sample.</p>}
      {latest.muted && <p>Microphone was muted at this sample.</p>}
      {lastSeen.size > 0 ? (
        <>
          <h4 className="font-semibold text-white">Observed audio issues</h4>
          <ul className="space-y-1">
            {Array.from(lastSeen).sort((a, b) => b[1] - a[1]).map(([issue, elapsed]) =>
              <li key={issue} className="flex items-start justify-between gap-2"><span>{AUDIO_ISSUE_LABELS[issue]}</span><span className="shrink-0 tabular-nums">Interval ending {offset(elapsed)}</span></li>,
            )}
          </ul>
        </>
      ) : <p>No audio issues were recorded in these samples.</p>}
      {report.mediaTruncated && <p className="text-surface-400">Only the most recent audio samples were retained.</p>}
    </>
  );
}

type Lookup = { state: "loading" | "error" | "unavailable" } | { state: "ready"; report: CompletedCallReport };
type ExportResult = { state: "idle" | "saving" | "error" } | { state: "saved"; path: string };

function ReportContents({ recordId }: { recordId: string }) {
  const [lookup, setLookup] = useState<Lookup>({ state: "loading" });
  const [attempt, setAttempt] = useState(0);
  const [result, setResult] = useState<ExportResult>({ state: "idle" });
  const exportPending = useRef(false);
  useEffect(() => {
    let current = true;
    callApi.getCompletedCallReport(recordId).then(report => {
      if (current) setLookup(report ? { state: "ready", report } : { state: "unavailable" });
    }).catch(() => { if (current) setLookup({ state: "error" }); });
    return () => { current = false; };
  }, [recordId, attempt]);

  async function saveReport() {
    if (exportPending.current) return;
    exportPending.current = true;
    setResult({ state: "saving" });
    try {
      const path = await callApi.exportCompletedCallReport(recordId);
      setResult({ state: "saved", path });
    } catch {
      setResult({ state: "error" });
    } finally {
      exportPending.current = false;
    }
  }

  if (lookup.state === "loading") return <p role="status">Loading call report…</p>;
  if (lookup.state === "error") {
    return (
      <div role="alert">Could not load this call report.{" "}
        <button type="button" className="underline focus-visible:ring-2" onClick={() => {
          setLookup({ state: "loading" });
          setAttempt(value => value + 1);
        }}>Retry</button>
      </div>
    );
  }
  if (lookup.state !== "ready") return <p role="status">No report was saved for this call.</p>;

  const { report } = lookup;
  return (
    <div className="space-y-2 select-text">
      <p className="font-semibold text-white">{endLabels[report.endReason]}</p>
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1">
        <Field label="Started">{utcTime(report.startedAt)}</Field>
        <Field label="Connected">{report.connectedAt ? utcTime(report.connectedAt) : "Not observed"}</Field>
        <Field label="Ended">{utcTime(report.endedAt)}</Field>
        {report.rtpStartup && <Field label="Connected duration">{duration(report.rtpStartup.connectedDurationMs)}</Field>}
        {report.schemaVersion === 2 && (
          <>
            <Field label="Answer source">{report.answerSource ? sourceLabels[report.answerSource] : "Not recorded"}</Field>
            <Field label="End source">{report.endSource ? sourceLabels[report.endSource] : "Not recorded"}</Field>
            <Field label="Furthest stage reached">{report.furthestStage ? stageLabels[report.furthestStage] : "Not recorded"}</Field>
          </>
        )}
        {report.sipStatus !== null && <Field label="SIP response">{report.sipStatus}</Field>}
        <Field label="Answer ACK">{ackLabels[report.answerAck]}</Field>
      </dl>
      {report.rtpPhases && <RtpPhaseTable phases={report.rtpPhases} connected={report.connectedAt !== null} />}
      {report.rtpStartup && <RtpStartupTable startup={report.rtpStartup} />}
      {report.schemaVersion === 1 && <p className="text-surface-400">This older report did not record action sources, call stages or RTP by phase.</p>}
      <MediaSummary report={report} />
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 border-t border-white/10 pt-2">
        <Field label="App version">{report.appVersion}</Field>
        <Field label="Build ID">{report.buildId ?? "Unavailable"}</Field>
        <Field label="Source revision">{report.buildRevision ?? "Unavailable"}</Field>
        <Field label="Launch ID">{report.launchId}</Field>
      </dl>
      <button type="button" disabled={result.state === "saving"} onClick={() => void saveReport()} className="btn btn-secondary btn-sm">
        <Download size={13} aria-hidden="true" />{result.state === "saving" ? "Exporting…" : "Export report as JSON"}
      </button>
      {result.state === "saved" && <p role="status" className="[overflow-wrap:anywhere]">Report saved to <span className="text-white">{result.path}</span></p>}
      {result.state === "error" && <p role="alert" className="text-danger-300">Could not save this report. Try exporting again.</p>}
    </div>
  );
}

export function CompletedCallReportSection({ recordId }: { recordId: string }) {
  const [visibility, setVisibility] = useState<"new" | "open" | "closed">("new");
  const contentId = useId();
  const open = visibility === "open";
  return (
    <section className="mt-3 border-t border-white/10 pt-2 text-xs text-surface-300">
      <button type="button" aria-expanded={open} aria-controls={contentId} onClick={() => setVisibility(open ? "closed" : "open")}
        className="flex w-full items-center justify-between gap-2 rounded-lg px-1 py-2 text-left font-semibold text-primary-300 hover:text-primary-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300">
        {open ? "Hide call report" : "View call report"}<ChevronDown aria-hidden="true" size={14} className={open ? "rotate-180" : ""} />
      </button>
      <div id={contentId} hidden={!open}>
        {visibility !== "new" && <ReportContents key={recordId} recordId={recordId} />}
      </div>
    </section>
  );
}
