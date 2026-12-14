use super::{CallDirection, CallHistoryType, CallRecord};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CallMediaIssue {
    NoIncomingRtp,
    NoOutgoingRtp,
    MicrophoneCapture,
    PlaybackStalled,
    InputDevice,
    OutputDevice,
    InputBuffer,
    OutputBuffer,
    NetworkLoss,
    SendError,
    ReceiveContract,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CallMediaSample {
    pub elapsed_ms: u64,
    pub final_sample: bool,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub input_callbacks: u64,
    pub output_callbacks: u64,
    pub network_gap_frames: u64,
    pub rx_expected: bool,
    pub tx_expected: bool,
    pub held: bool,
    pub muted: bool,
    pub issues: Vec<CallMediaIssue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CallEndReason {
    LocalHangup,
    LocalDecline,
    RemoteBye,
    RemoteCancel,
    LocalRedirect,
    SetupTimeout,
    SignalingTimeout,
    SipFailure,
    TransportFailure,
    MediaFailure,
    Transfer,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnswerAckStatus {
    NotExpected,
    Unconfirmed,
    Received,
    TimedOut,
    ReceivedLate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CallActionSource {
    MainWindow,
    IncomingWindow,
    Hotkey,
    AutoAnswer,
    RemotePeer,
    Application,
}

/// Ordered milestones of the initial call setup. Retransmits and hold/resume
/// cannot move the reported milestone backwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CallProgressStage {
    Setup,
    Proceeding,
    Ringing,
    EarlyMedia,
    Answering,
    MediaReady,
    Connected,
    AnswerAcknowledged,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CallRtpCounters {
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub network_gap_frames: u64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CallRtpPhases {
    pub before_answer: Option<CallRtpCounters>,
    pub after_answer: Option<CallRtpCounters>,
}

/// Local audio packet observations relative to the first successful answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CallRtpStartup {
    pub connected_duration_ms: u64,
    pub rx_expected: bool,
    pub tx_expected: bool,
    pub first_rx_ms: Option<u64>,
    pub first_tx_ms: Option<u64>,
    pub rx_packets_first3s: u64,
    pub tx_packets_first3s: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallEndEvidence {
    pub ended_at: String,
    pub connected_at: Option<String>,
    pub end_reason: CallEndReason,
    pub sip_status: Option<u16>,
    pub answer_ack: AnswerAckStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_source: Option<CallActionSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_source: Option<CallActionSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub furthest_stage: Option<CallProgressStage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtp_phases: Option<CallRtpPhases>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtp_startup: Option<CallRtpStartup>,
    pub media: Vec<CallMediaSample>,
    pub media_truncated: bool,
}

/// This is both the IPC model and the entire local JSON export. CallRecord and
/// live diagnostics also contain private identities and must never be embedded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletedCallReport {
    pub schema_version: u8,
    pub report_id: Uuid,
    pub launch_id: Uuid,
    pub app_version: String,
    pub build_id: Option<String>,
    pub build_revision: Option<String>,
    pub direction: CallDirection,
    pub started_at: String,
    #[serde(flatten)]
    pub evidence: CallEndEvidence,
}

impl CompletedCallReport {
    pub(crate) fn from_terminal_call(
        record: &CallRecord,
        evidence: CallEndEvidence,
        launch_id: Uuid,
        build_id: Option<&str>,
    ) -> Option<Self> {
        Some(Self {
            schema_version: 2,
            report_id: record.id.parse().ok()?,
            launch_id,
            app_version: env!("CARGO_PKG_VERSION").into(),
            build_id: build_id.map(str::to_owned),
            build_revision: option_env!("CALLTRIX_SOURCE_REVISION").map(str::to_owned),
            direction: match record.call_type {
                CallHistoryType::Outgoing => CallDirection::Outgoing,
                _ => CallDirection::Incoming,
            },
            started_at: record.started_at.clone(),
            evidence,
        })
    }

    pub(crate) fn is_valid_for(&self, id: &str) -> bool {
        let digest = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
        let timestamp = |s: &str| s.len() <= 40 && crate::timestamps::parse_utc(s).is_some();
        matches!(self.schema_version, 1 | 2)
            && Uuid::parse_str(id) == Ok(self.report_id)
            && !self.app_version.is_empty()
            && self.app_version.len() <= 80
            && self
                .app_version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
            && self
                .build_id
                .as_deref()
                .is_none_or(|s| s.len() == 64 && digest(s))
            && self
                .build_revision
                .as_deref()
                .is_none_or(|s| matches!(s.len(), 40 | 64) && digest(s))
            && timestamp(&self.started_at)
            && timestamp(&self.evidence.ended_at)
            && self.evidence.connected_at.as_deref().is_none_or(timestamp)
            && self
                .evidence
                .sip_status
                .is_none_or(|s| (100..=699).contains(&s))
    }
}
