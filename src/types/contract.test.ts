// TS ⇔ Rust contract tests (R1 / TD-11)
//
// These tests load the shared JSON fixtures in `tests/contract/` (also
// consumed by the Rust `models::contract_tests` module) and reconstruct each
// shape using typed object literals. If a field is renamed/removed/added on
// the TypeScript side, the typed literal fails to compile (excess/missing
// property). If the fixture and the TypeScript shape disagree, `toEqual`
// fails. Together with the Rust round-trip test this pins both sides of the
// IPC contract.

import { describe, expect, it } from "vitest";
import popupPlacementFixture from "../../tests/contract/call_popup_placement_request.json";
import hangupTriggers from "../../tests/contract/hangup_triggers.json";
import popupPlacementsFixture from "../../tests/contract/call_popup_placements.json";
import popupLifecycleStatusesFixture from "../../tests/contract/call_popup_lifecycle_statuses.json";
import importContactsFixture from "../../tests/contract/import_contacts_result.json";
import registrationStatusesFixture from "../../tests/contract/registration_statuses.json";
import sipTransportsFixture from "../../tests/contract/sip_transports.json";
import declinedFixture from "../../tests/contract/call_record_declined.json";
import accountFixture from "../../tests/contract/account.json";
import accountPayloadFixture from "../../tests/contract/account_payload.json";
import activeCallFixture from "../../tests/contract/active_call.json";
import callStateEventsFixture from "../../tests/contract/call_state_events.json";
import answerAudioFixture from "../../tests/contract/answer_audio_preferences.json";
import callQualityFixture from "../../tests/contract/call_quality_diagnostics.json";
import callRecordFixture from "../../tests/contract/call_record.json";
import completedCallReportFixture from "../../tests/contract/completed_call_report.json";
import contactFixture from "../../tests/contract/contact.json";
import incomingRedirectFixture from "../../tests/contract/incoming_redirect_payload.json";
import incomingCallStatusFixture from "../../tests/contract/incoming_call_status.json";
import myDayQueryFixture from "../../tests/contract/my_day_query.json";
import myDayRangesFixture from "../../tests/contract/my_day_ranges.json";
import myDaySummaryFixture from "../../tests/contract/my_day_summary.json";
import operatorNoteContextFixture from "../../tests/contract/operator_note_context.json";
import operatorNoteContextNullsFixture from "../../tests/contract/operator_note_context_nulls.json";
import operatorNoteFixture from "../../tests/contract/operator_note.json";
import operatorNotePayloadFixture from "../../tests/contract/operator_note_payload.json";
import operatorNoteSummaryFixture from "../../tests/contract/operator_note_summary.json";
import operatorReminderDueEventFixture from "../../tests/contract/operator_reminder_due_event.json";
import transferFixture from "../../tests/contract/transfer_payload.json";

import type {
  Account,
  AccountPayload,
  ActiveCall,
  CallMediaSecurity,
  CallStateEvent,
  AnswerAudioPreferences,
  CallQualityDiagnostics,
  CallPopupPlacement,
  CallPopupPlacementRequest,
  CallPopupLifecycleStatus,
  ImportContactsResult,
  HangupTrigger,
  RegistrationStatus,
  CallRecord,
  CompletedCallReport,
  Contact,
  IncomingRedirectPayload,
  IncomingCallStatus,
  MyDayQuery,
  MyDayRange,
  MyDaySummary,
  OperatorNote,
  OperatorNoteContext,
  OperatorNotePayload,
  OperatorNoteSummary,
  OperatorReminderDueEvent,
  TransferPayload,
  Transport,
} from "./index";

const fixtures = {
  "account.json": accountFixture,
  "account_payload.json": accountPayloadFixture,
  "active_call.json": activeCallFixture,
  "call_quality_diagnostics.json": callQualityFixture,
  "call_record.json": callRecordFixture,
  "contact.json": contactFixture,
  "incoming_redirect_payload.json": incomingRedirectFixture,
  "incoming_call_status.json": incomingCallStatusFixture,
  "operator_note_context.json": operatorNoteContextFixture,
  "operator_note_context_nulls.json": operatorNoteContextNullsFixture,
  "operator_note.json": operatorNoteFixture,
  "operator_note_payload.json": operatorNotePayloadFixture,
  "operator_note_summary.json": operatorNoteSummaryFixture,
  "operator_reminder_due_event.json": operatorReminderDueEventFixture,
  "transfer_payload.json": transferFixture,
};

function fixture<K extends keyof typeof fixtures>(name: K): (typeof fixtures)[K] {
  return fixtures[name];
}

describe("TS ⇔ Rust contract", () => {
  it("distinguishes the account transport policy from observed call security", () => {
    const transports: Transport[] = ["udp", "tcp", "udpTcp", "tls"];
    const mediaSecurity: CallMediaSecurity[] = ["udpRtp", "tcpRtp", "tlsRtp", "tlsSrtp"];
    expect({ transports, mediaSecurity }).toEqual(sipTransportsFixture);
  });

  it("distinguishes a ringing-only decline from automatic cleanup", () => {
    const triggers: HangupTrigger[] = ["application", "decline"];
    expect(triggers).toEqual(hangupTriggers);
  });

  it("matches the closed native popup lifecycle statuses", () => {
    const statuses: CallPopupLifecycleStatus[] = ["ready", "invalid_route", "runtime_error", "unhandled_rejection"];
    expect(statuses).toEqual(popupLifecycleStatusesFixture);
  });

  it("matches native popup placement, import results and registration states", () => {
    const popup: CallPopupPlacementRequest = { ...popupPlacementFixture, kind: "incomingCall" };
    expect(popup).toEqual(popupPlacementFixture);
    const placements: CallPopupPlacement[] = [{ x: -640, y: 120 }, null];
    expect(placements).toEqual(popupPlacementsFixture);
    const imported: ImportContactsResult = { imported: importContactsFixture.imported, errors: importContactsFixture.errors.map(row => ({ row: row.row, message: row.message })) };
    expect(imported).toEqual(importContactsFixture);
    const statuses: RegistrationStatus[] = ["unregistered", "registering", "registered", "unregistering", "unregisterFailed"];
    expect(statuses).toEqual(registrationStatusesFixture);
    const declined: CallRecord = { ...declinedFixture, callType: "declined" };
    expect(declined).toEqual(declinedFixture);
  });

  it("Account matches the fixture", () => {
    const fx = fixture("account.json");
    const account: Account = {
      id: fx.id,
      label: fx.label,
      server: fx.server,
      port: fx.port,
      username: fx.username,
      domain: fx.domain,
      authId: fx.authId,
      hasPassword: fx.hasPassword,
      displayName: fx.displayName,
      dialingPrefix: fx.dialingPrefix,
      proxy: fx.proxy,
      transport: fx.transport as Account["transport"],
      srtp: fx.srtp as Account["srtp"],
      iceEnabled: fx.iceEnabled,
      stunServer: fx.stunServer,
      keepAlive: fx.keepAlive,
      registerRefresh: fx.registerRefresh,
      publishPresence: fx.publishPresence,
      enabled: fx.enabled,
      registrationStatus: fx.registrationStatus as Account["registrationStatus"],
    };
    expect(account).toEqual(fx);
  });

  it("AccountPayload matches the fixture", () => {
    const fx = fixture("account_payload.json");
    const payload: AccountPayload = {
      label: fx.label,
      server: fx.server,
      port: fx.port,
      username: fx.username,
      domain: fx.domain,
      authId: fx.authId,
      password: fx.password,
      displayName: fx.displayName,
      dialingPrefix: fx.dialingPrefix,
      proxy: fx.proxy,
      transport: fx.transport as AccountPayload["transport"],
      srtp: fx.srtp as AccountPayload["srtp"],
      iceEnabled: fx.iceEnabled,
      stunServer: fx.stunServer,
      keepAlive: fx.keepAlive,
      registerRefresh: fx.registerRefresh,
      publishPresence: fx.publishPresence,
      enabled: fx.enabled,
    };
    expect(payload).toEqual(fx);
  });

  it("ActiveCall matches the fixture", () => {
    const fx = fixture("active_call.json");
    const call: ActiveCall = {
      id: fx.id,
      callId: fx.callId,
      remoteUri: fx.remoteUri,
      remoteName: fx.remoteName,
      remoteNumber: fx.remoteNumber,
      direction: fx.direction as ActiveCall["direction"],
      state: fx.state as ActiveCall["state"],
      startedAt: fx.startedAt,
      connectedAt: fx.connectedAt,
      durationSecs: fx.durationSecs,
      isMuted: fx.isMuted,
      isOnHold: fx.isOnHold,
      isRecording: fx.isRecording,
      isEncrypted: fx.isEncrypted,
      mediaSecurity: "tlsSrtp",
      inConference: fx.inConference,
      localVideoEnabled: fx.localVideoEnabled,
      remoteOfferedVideo: fx.remoteOfferedVideo,
      videoNegotiated: fx.videoNegotiated,
      videoCodec: fx.videoCodec,
      remoteMediaStarted: fx.remoteMediaStarted,
      accountId: fx.accountId,
    };
    expect(call).toEqual(fx);
    expect(call.isEncrypted).toBe(true);
  });

  it("call state events carry negotiated security or a secure audio failure", () => {
    const events: CallStateEvent[] = [
      { callId: 42, state: "ringing" },
      { callId: 42, state: "connected", mediaSecurity: "tlsSrtp" },
      { callId: 43, state: "connected", mediaSecurity: "tlsRtp" },
      { callId: 44, state: "onHold", mediaSecurity: "udpRtp" },
      { callId: 45, state: "disconnected", mediaError: "secureAudioNegotiationFailed" },
    ];
    expect(events).toEqual(callStateEventsFixture);
  });

  it("AnswerAudioPreferences matches the pre-answer mute settings", () => {
    const audio: AnswerAudioPreferences = { microphoneMuted: true, speakerMuted: false };
    expect(audio).toEqual(answerAudioFixture);
  });

  it("IncomingCallStatus matches the exact-call fixture", () => {
    const fx = fixture("incoming_call_status.json");
    const status: IncomingCallStatus = {
      callId: fx.callId,
      state: fx.state as IncomingCallStatus["state"],
      direction: fx.direction as IncomingCallStatus["direction"],
    };
    expect(status).toEqual(fx);
  });

  it("CallRecord matches the fixture", () => {
    const fx = fixture("call_record.json");
    const record: CallRecord = {
      id: fx.id,
      remoteName: fx.remoteName,
      remoteNumber: fx.remoteNumber,
      callType: fx.callType as CallRecord["callType"],
      startedAt: fx.startedAt,
      durationSecs: fx.durationSecs,
      accountId: fx.accountId,
    };
    expect(record).toEqual(fx);
  });

  it("CompletedCallReport matches the signaling and media fixture", () => {
    const fx = completedCallReportFixture;
    const report: CompletedCallReport = {
      schemaVersion: 2,
      reportId: fx.reportId,
      appVersion: fx.appVersion,
      buildId: fx.buildId,
      buildRevision: fx.buildRevision,
      launchId: fx.launchId,
      direction: "incoming",
      startedAt: fx.startedAt,
      endedAt: fx.endedAt,
      connectedAt: fx.connectedAt,
      endReason: "remoteBye",
      answerSource: "incomingWindow",
      endSource: "remotePeer",
      furthestStage: "answerAcknowledged",
      rtpPhases: {
        beforeAnswer: { rxPackets: 0, txPackets: 0, networkGapFrames: 0 },
        afterAnswer: { rxPackets: 210, txPackets: 500, networkGapFrames: 2 },
      },
      rtpStartup: {
        connectedDurationMs: 10000,
        rxExpected: true,
        txExpected: true,
        firstRxMs: 84,
        firstTxMs: 12,
        rxPacketsFirst3s: 146,
        txPacketsFirst3s: 150,
      },
      sipStatus: null,
      answerAck: "received",
      mediaTruncated: fx.mediaTruncated,
      media: fx.media.map(sample => ({
        elapsedMs: sample.elapsedMs,
        finalSample: sample.finalSample,
        rxPackets: sample.rxPackets,
        txPackets: sample.txPackets,
        inputCallbacks: sample.inputCallbacks,
        outputCallbacks: sample.outputCallbacks,
        networkGapFrames: sample.networkGapFrames,
        rxExpected: sample.rxExpected,
        txExpected: sample.txExpected,
        held: sample.held,
        muted: sample.muted,
        issues: ["noIncomingRtp"],
      })),
    };
    expect(report).toEqual(fx);
  });

  it("matches the supported My Day ranges and account filter", () => {
    const ranges: MyDayRange[] = ["today", "yesterday", "last7", "last30"];
    const query: MyDayQuery = { range: "last7", accountId: "test-account" };
    expect(ranges).toStrictEqual(myDayRangesFixture);
    expect(query).toStrictEqual(myDayQueryFixture);
  });

  it("matches the My Day aggregates, open session and unavailable comparison timing", () => {
    const fx = myDaySummaryFixture;
    const calls = (counts: typeof fx.calls | typeof fx.previousCalls): MyDaySummary["calls"] => ({
      answered: counts.answered,
      missed: counts.missed,
      declined: counts.declined,
      outgoing: counts.outgoing,
      connected: counts.connected,
      talkSecs: counts.talkSecs,
      longestSecs: counts.longestSecs,
      autoAnswers: counts.autoAnswers,
      manualAnswers: counts.manualAnswers,
      timedAnswers: counts.timedAnswers,
      withinTenSecs: counts.withinTenSecs,
      medianAnswerMs: counts.medianAnswerMs,
    });
    const summary: MyDaySummary = {
      previousStartMs: fx.previousStartMs,
      startMs: fx.startMs,
      endMs: fx.endMs,
      asOfMs: fx.asOfMs,
      refreshAtMs: fx.refreshAtMs,
      sessions: fx.sessions.map(({ startMs, endMs }) => ({ startMs, endMs })),
      calls: calls(fx.calls),
      previousCalls: calls(fx.previousCalls),
      hourly: fx.hourly,
      reminders: {
        scheduled: fx.reminders.scheduled,
        completed: fx.reminders.completed,
        overdue: fx.reminders.overdue,
        nextDueMs: fx.reminders.nextDueMs,
      },
    };
    expect(summary).toStrictEqual(fx);
    expect(summary.hourly).toHaveLength(24);
    expect(summary.sessions[summary.sessions.length - 1].endMs).toBeNull();
    expect(summary.previousCalls.medianAnswerMs).toBeNull();
  });

  it("OperatorNote matches the fixture", () => {
    const fx = fixture("operator_note.json");
    const note: OperatorNote = {
      id: fx.id,
      body: fx.body,
      dueAtUtc: fx.dueAtUtc,
      createdAt: fx.createdAt,
      updatedAt: fx.updatedAt,
      completedAt: fx.completedAt,
      notificationAttemptedAt: fx.notificationAttemptedAt,
      contactId: fx.contactId,
      callRecordId: fx.callRecordId,
      accountId: fx.accountId,
      subjectName: fx.subjectName,
      subjectNumber: fx.subjectNumber,
    };
    expect(note).toEqual(fx);
  });

  it("OperatorNotePayload matches nullable Rust fields", () => {
    const fx = fixture("operator_note_payload.json");
    const payload: OperatorNotePayload = {
      body: fx.body,
      dueAtUtc: fx.dueAtUtc,
      contactId: fx.contactId,
      callRecordId: fx.callRecordId,
      accountId: fx.accountId,
      subjectName: fx.subjectName,
      subjectNumber: fx.subjectNumber,
    };
    expect(payload).toEqual(fx);
  });

  it("OperatorNoteContext matches populated and null Rust fields", () => {
    const populatedFixture = fixture("operator_note_context.json");
    const populated: OperatorNoteContext = {
      contactId: populatedFixture.contactId,
      callRecordId: populatedFixture.callRecordId,
      accountId: populatedFixture.accountId,
      subjectName: populatedFixture.subjectName,
      subjectNumber: populatedFixture.subjectNumber,
    };
    expect(populated).toEqual(populatedFixture);

    const nullsFixture = fixture("operator_note_context_nulls.json");
    const nulls: OperatorNoteContext = {
      contactId: nullsFixture.contactId,
      callRecordId: nullsFixture.callRecordId,
      accountId: nullsFixture.accountId,
      subjectName: nullsFixture.subjectName,
      subjectNumber: nullsFixture.subjectNumber,
    };
    expect(nulls).toEqual(nullsFixture);
  });

  it("OperatorNoteContext permits an omitted optional context", () => {
    const omitted: OperatorNoteContext = {};
    expect(omitted).toEqual({});
  });

  it("OperatorNoteSummary matches the fixture", () => {
    const fx = fixture("operator_note_summary.json");
    const summary: OperatorNoteSummary = {
      openCount: fx.openCount,
      dueCount: fx.dueCount,
      completedCount: fx.completedCount,
    };
    expect(summary).toEqual(fx);
  });

  it("OperatorReminderDueEvent matches the privacy-safe count-only fixture", () => {
    const fx = fixture("operator_reminder_due_event.json");
    const event: OperatorReminderDueEvent = {
      count: fx.count,
    };
    expect(event).toEqual(fx);
    expect(Object.keys(event)).toEqual(["count"]);
  });

  it("rejects malformed Notes shapes at compile time", () => {
    // @ts-expect-error body is required by both the Rust and TypeScript payloads.
    const missingBody: OperatorNotePayload = { dueAtUtc: null };
    // @ts-expect-error dueAtUtc is required even when its value is null.
    const missingDueAt: OperatorNotePayload = { body: "Synthetic note" };
    const stringCounter: OperatorNoteSummary = {
      // @ts-expect-error summary counters are numeric in the serialized contract.
      openCount: "1",
      dueCount: 0,
      completedCount: 0,
    };
    const contentBearingEvent: OperatorReminderDueEvent = {
      count: 1,
      // @ts-expect-error due events expose only a count, never note content.
      body: "This must never cross the event boundary",
    };

    expect([
      missingBody,
      missingDueAt,
      stringCounter,
      contentBearingEvent,
    ]).toHaveLength(4);
  });

  it("CallQualityDiagnostics matches the fixture", () => {
    const fx = fixture("call_quality_diagnostics.json");
    const diagnostics: CallQualityDiagnostics = {
      activeInputDevice: fx.activeInputDevice,
      activeOutputDevice: fx.activeOutputDevice,
      rtpInputDeviceAvailable: fx.rtpInputDeviceAvailable,
      rtpOutputDeviceAvailable: fx.rtpOutputDeviceAvailable,
      rtpInputDeviceErrors: fx.rtpInputDeviceErrors,
      rtpOutputDeviceErrors: fx.rtpOutputDeviceErrors,
      rtpOutputRecoveries: fx.rtpOutputRecoveries,
      rtpQualityIssues: fx.rtpQualityIssues,
      callId: fx.callId,
      state: fx.state as CallQualityDiagnostics["state"],
      codec: fx.codec,
      durationSecs: fx.durationSecs,
      localPort: fx.localPort,
      hasRemoteAddr: fx.hasRemoteAddr,
      isMuted: fx.isMuted,
      isOnHold: fx.isOnHold,
      rtpTxExpected: fx.rtpTxExpected,
      rtpRxExpected: fx.rtpRxExpected,
      recvPackets: fx.recvPackets,
      rtpRxWrongPayloads: fx.rtpRxWrongPayloads,
      rtpRxInvalidPayloadSizes: fx.rtpRxInvalidPayloadSizes,
      rtpInputOverruns: fx.rtpInputOverruns,
      rtpInputLatencyDrops: fx.rtpInputLatencyDrops,
      rtpInputStarvationFrames: fx.rtpInputStarvationFrames,
      rtpInputStarvationSamples: fx.rtpInputStarvationSamples,
      rtpInputDriftExpandedFrames: fx.rtpInputDriftExpandedFrames,
      rtpInputDriftCompressedFrames: fx.rtpInputDriftCompressedFrames,
      rtpInputQueueDepthSamples: fx.rtpInputQueueDepthSamples,
      rtpInputLimiterHits: fx.rtpInputLimiterHits,
      rtpInputProcessedSamples: fx.rtpInputProcessedSamples,
      rtpUplinkRmsDbfs: fx.rtpUplinkRmsDbfs,
      rtpUplinkPeakDbfs: fx.rtpUplinkPeakDbfs,
      rtpSendLateFrames: fx.rtpSendLateFrames,
      rtpTxPackets: fx.rtpTxPackets,
      rtpTxWouldBlock: fx.rtpTxWouldBlock,
      rtpTxErrors: fx.rtpTxErrors,
      rtpOutputUnderruns: fx.rtpOutputUnderruns,
      rtpRemoteSourceChanges: fx.rtpRemoteSourceChanges,
      jbPacketsReceived: fx.jbPacketsReceived,
      jbPacketsPlayed: fx.jbPacketsPlayed,
      jbPacketsLost: fx.jbPacketsLost,
      jbPacketsLate: fx.jbPacketsLate,
      jbPacketsDuplicate: fx.jbPacketsDuplicate,
      jbUnderruns: fx.jbUnderruns,
      jbCurrentDepth: fx.jbCurrentDepth,
      jbPacketsAccepted: fx.jbPacketsAccepted,
      jbTargetDepth: fx.jbTargetDepth,
      jbNetworkGapFrames: fx.jbNetworkGapFrames,
      jbPlcGenerated: fx.jbPlcGenerated,
      jbEmptyFrames: fx.jbEmptyFrames,
      jbPrefetchFrames: fx.jbPrefetchFrames,
      jbRebufferEvents: fx.jbRebufferEvents,
      jbRebufferFrames: fx.jbRebufferFrames,
      jbCapacityDiscards: fx.jbCapacityDiscards,
      jbIntentionalDiscards: fx.jbIntentionalDiscards,
      jbStreamResets: fx.jbStreamResets,
      jbManualResets: fx.jbManualResets,
      jbSsrcSwitches: fx.jbSsrcSwitches,
      jbInterarrivalJitterTicks: fx.jbInterarrivalJitterTicks,
      jbInterarrivalJitterPeakTicks: fx.jbInterarrivalJitterPeakTicks,
    };
    expect(diagnostics).toEqual(fx);
  });

  it("Contact matches the fixture", () => {
    const fx = fixture("contact.json");
    const contact: Contact = {
      id: fx.id,
      name: fx.name,
      number: fx.number,
      phone: fx.phone,
      mobile: fx.mobile,
      email: fx.email,
      company: fx.company,
      notes: fx.notes,
      starred: fx.starred,
      presence: fx.presence as Contact["presence"],
      avatarUrl: fx.avatarUrl,
    };
    expect(contact).toEqual(fx);
  });

  it("TransferPayload matches the fixture", () => {
    const fx = fixture("transfer_payload.json");
    const payload: TransferPayload = {
      callId: fx.callId,
      targetNumber: fx.targetNumber,
      attended: fx.attended,
    };
    expect(payload).toEqual(fx);
  });

  it("IncomingRedirectPayload matches the fixture", () => {
    const fx = fixture("incoming_redirect_payload.json");
    const payload: IncomingRedirectPayload = {
      callId: fx.callId,
      targetNumber: fx.targetNumber,
    };
    expect(payload).toEqual(fx);
  });
});
