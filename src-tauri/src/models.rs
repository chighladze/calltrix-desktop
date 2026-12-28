// Models — Rust types matching TypeScript types/index.ts via serde

use serde::{
    de::{self, Visitor},
    Deserialize, Deserializer, Serialize,
};
use std::{fmt, marker::PhantomData};

pub const DEFAULT_AUDIO_CODECS: &str = "PCMA,PCMU";
pub const DEFAULT_MICROPHONE_VOLUME: f32 = 0.7;
pub const DEFAULT_ANSWER_HOTKEY: &str = "F2";

fn is_false(value: &bool) -> bool {
    !*value
}

// ─── Account ──────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    #[default]
    Udp,
    Tcp,
    #[serde(rename = "udpTcp")]
    UdpTcp,
    Tls,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum SrtpMode {
    #[default]
    Disabled,
    Optional,
    Required,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RegistrationStatus {
    Simple(RegistrationStatusSimple),
    Error { error: RegistrationError },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RegistrationStatusSimple {
    Unregistered,
    Unregistering,
    #[serde(rename = "unregisterFailed")]
    UnregisterFailed,
    Registering,
    Registered,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistrationError {
    pub message: String,
}

impl Default for RegistrationStatus {
    fn default() -> Self {
        Self::Simple(RegistrationStatusSimple::Unregistered)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StartupRecoveryNotice {
    pub kind: String,
    pub severity: String,
    pub message: String,
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub label: String,
    pub server: String,
    pub port: u16,
    pub username: String,
    pub domain: String,
    pub auth_id: String,
    #[serde(default, skip_serializing)]
    pub password: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_password: bool,
    pub display_name: String,
    #[serde(default)]
    pub dialing_prefix: String,
    pub proxy: String,
    pub transport: Transport,
    pub srtp: SrtpMode,
    pub ice_enabled: bool,
    pub stun_server: String,
    pub keep_alive: u32,
    pub register_refresh: u32,
    pub publish_presence: bool,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registration_status: Option<RegistrationStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountPayload {
    pub label: String,
    pub server: String,
    pub port: u16,
    pub username: String,
    pub domain: String,
    pub auth_id: String,
    #[serde(default)]
    pub password: Option<String>,
    pub display_name: String,
    #[serde(default)]
    pub dialing_prefix: String,
    pub proxy: String,
    pub transport: Transport,
    pub srtp: SrtpMode,
    pub ice_enabled: bool,
    pub stun_server: String,
    pub keep_alive: u32,
    pub register_refresh: u32,
    pub publish_presence: bool,
    pub enabled: bool,
}

// ─── Call ─────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CallDirection {
    Outgoing,
    Incoming,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum CallState {
    #[default]
    Idle,
    Dialing,
    Ringing,
    Early,
    Connecting,
    Connected,
    OnHold,
    Transferring,
    Disconnected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CallHistoryType {
    Outgoing,
    Incoming,
    Missed,
    Declined,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveCall {
    pub id: String,
    pub call_id: u32,
    pub remote_uri: String,
    pub remote_name: String,
    pub remote_number: String,
    pub direction: CallDirection,
    pub state: CallState,
    pub started_at: Option<String>,
    pub connected_at: Option<String>,
    pub duration_secs: u64,
    pub is_muted: bool,
    pub is_on_hold: bool,
    pub is_recording: bool,
    pub is_encrypted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_security: Option<CallMediaSecurity>,
    pub in_conference: bool,
    pub local_video_enabled: bool,
    pub remote_offered_video: bool,
    pub video_negotiated: bool,
    pub video_codec: Option<String>,
    pub account_id: String,
    #[serde(default)]
    pub remote_media_started: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActiveAudioDevice {
    pub active_name: Option<String>,
    pub switch_pending: bool,
    pub follows_default: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PopupPhysicalPosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CallPopupPlacementRequest {
    pub label: String,
    pub kind: CallPopupKind,
    pub saved_position: Option<PopupPhysicalPosition>,
    pub randomize: bool,
    pub focus: bool,
    pub bring_main_to_front: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CallPopupKind {
    IncomingCall,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CallPopupLifecycleStatus {
    Ready,
    InvalidRoute,
    RuntimeError,
    UnhandledRejection,
}

/// The renderer can identify an action, never the window that initiated it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum HangupTrigger {
    Application,
    Decline,
}

/// Applied to the new audio session before it can capture or play a frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnswerAudioPreferences {
    pub microphone_muted: bool,
    pub speaker_muted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IncomingCallStatus {
    pub call_id: u32,
    pub state: CallState,
    pub direction: CallDirection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallQualityDiagnostics {
    pub call_id: u32,
    #[serde(default)]
    pub active_input_device: Option<ActiveAudioDevice>,
    #[serde(default)]
    pub active_output_device: Option<ActiveAudioDevice>,
    #[serde(default)]
    pub rtp_input_device_available: bool,
    #[serde(default)]
    pub rtp_output_device_available: bool,
    #[serde(default)]
    pub rtp_input_device_errors: u64,
    #[serde(default)]
    pub rtp_output_device_errors: u64,
    #[serde(default)]
    pub rtp_output_recoveries: u64,
    #[serde(default)]
    pub rtp_quality_issues: Vec<CallMediaIssue>,
    pub state: CallState,
    pub codec: String,
    pub duration_secs: u64,
    pub local_port: u16,
    pub has_remote_addr: bool,
    pub is_muted: bool,
    pub is_on_hold: bool,
    pub rtp_tx_expected: bool,
    pub rtp_rx_expected: bool,
    pub recv_packets: u32,
    pub rtp_rx_wrong_payloads: u64,
    pub rtp_rx_invalid_payload_sizes: u64,
    pub rtp_input_overruns: u64,
    pub rtp_input_latency_drops: u64,
    pub rtp_input_starvation_frames: u64,
    pub rtp_input_starvation_samples: u64,
    pub rtp_input_drift_expanded_frames: u64,
    pub rtp_input_drift_compressed_frames: u64,
    pub rtp_input_queue_depth_samples: u64,
    pub rtp_input_limiter_hits: u64,
    pub rtp_input_processed_samples: u64,
    pub rtp_uplink_rms_dbfs: Option<f32>,
    pub rtp_uplink_peak_dbfs: Option<f32>,
    pub rtp_send_late_frames: u64,
    pub rtp_tx_packets: u64,
    pub rtp_tx_would_block: u64,
    pub rtp_tx_errors: u64,
    pub rtp_output_underruns: u64,
    pub rtp_remote_source_changes: u32,
    pub jb_packets_received: u32,
    pub jb_packets_played: u32,
    pub jb_packets_lost: u32,
    pub jb_packets_late: u32,
    pub jb_packets_duplicate: u32,
    pub jb_underruns: u32,
    pub jb_current_depth: u16,
    pub jb_packets_accepted: u32,
    pub jb_target_depth: u16,
    pub jb_network_gap_frames: u32,
    pub jb_plc_generated: u32,
    pub jb_empty_frames: u32,
    pub jb_prefetch_frames: u32,
    pub jb_rebuffer_events: u32,
    pub jb_rebuffer_frames: u32,
    pub jb_capacity_discards: u32,
    pub jb_intentional_discards: u32,
    pub jb_stream_resets: u32,
    pub jb_manual_resets: u32,
    pub jb_ssrc_switches: u32,
    pub jb_interarrival_jitter_ticks: u32,
    pub jb_interarrival_jitter_peak_ticks: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallRecord {
    pub id: String,
    pub remote_name: String,
    pub remote_number: String,
    pub call_type: CallHistoryType,
    pub started_at: String,
    pub duration_secs: u64,
    pub account_id: String,
}

mod call_report;
pub use call_report::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum MyDayRange {
    Today,
    Yesterday,
    Last7,
    Last30,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MyDayQuery {
    pub range: MyDayRange,
    pub account_id: Option<String>,
}

/// Only aggregate counts and session times cross the window boundary.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MyDaySummary {
    pub previous_start_ms: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub as_of_ms: i64,
    pub refresh_at_ms: i64,
    pub sessions: Vec<MyDaySession>,
    pub calls: MyDayCalls,
    pub previous_calls: MyDayCalls,
    pub hourly: [u32; 24],
    pub reminders: MyDayReminders,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MyDaySession {
    pub start_ms: i64,
    pub end_ms: Option<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MyDayCalls {
    pub answered: u32,
    pub missed: u32,
    pub declined: u32,
    pub outgoing: u32,
    pub connected: u32,
    pub talk_secs: u64,
    pub longest_secs: u64,
    pub auto_answers: u32,
    pub manual_answers: u32,
    pub timed_answers: u32,
    pub within_ten_secs: u32,
    pub median_answer_ms: Option<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MyDayReminders {
    pub scheduled: u32,
    pub completed: u32,
    pub overdue: u32,
    pub next_due_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DtmfPayload {
    pub call_id: u32,
    pub digits: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferPayload {
    pub call_id: u32,
    pub target_number: String,
    pub attended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingRedirectPayload {
    pub call_id: u32,
    pub target_number: String,
}

// ─── Contact ──────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum PresenceStatus {
    #[default]
    Unknown,
    Offline,
    Online,
    Away,
    Busy,
    OnThePhone,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Contact {
    pub id: String,
    pub name: String,
    pub number: String,
    pub phone: String,
    pub mobile: String,
    pub email: String,
    pub company: String,
    pub notes: String,
    pub starred: bool,
    pub presence: PresenceStatus,
    pub avatar_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactPayload {
    pub name: String,
    pub number: String,
    pub phone: String,
    pub mobile: String,
    pub email: String,
    pub company: String,
    pub notes: String,
    pub starred: bool,
}

// ─── Operator notes and reminders ─────────────────────────────────────────────

pub(crate) const MAX_OPERATOR_NOTE_BODY_BYTES: usize = 16 * 1_024;
pub(crate) const MAX_OPERATOR_NOTE_CONTEXT_ID_BYTES: usize = 512;
pub(crate) const MAX_OPERATOR_NOTE_SUBJECT_BYTES: usize = 640;
pub(crate) const MAX_OPERATOR_NOTE_DUE_TIMESTAMP_BYTES: usize = 128;

struct BoundedString<const MAX_BYTES: usize>(String);

struct BoundedStringVisitor<const MAX_BYTES: usize>(PhantomData<String>);

impl<'de, const MAX_BYTES: usize> Visitor<'de> for BoundedStringVisitor<MAX_BYTES> {
    type Value = BoundedString<MAX_BYTES>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "a UTF-8 string no longer than {MAX_BYTES} bytes")
    }

    fn visit_borrowed_str<E>(self, value: &str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.visit_str(value)
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        if value.len() > MAX_BYTES {
            return Err(E::invalid_length(value.len(), &self));
        }
        Ok(BoundedString(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        if value.len() > MAX_BYTES {
            return Err(E::invalid_length(value.len(), &self));
        }
        Ok(BoundedString(value))
    }
}

impl<'de, const MAX_BYTES: usize> Deserialize<'de> for BoundedString<MAX_BYTES> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        // `deserialize_str` lets serde_json offer unescaped input as a borrowed
        // slice, so the byte cap is checked before this model allocates its
        // owned `String`. Escaped strings may still require parser scratch
        // allocation; process-wide Tauri IPC envelope limits are outside this
        // model boundary.
        deserializer.deserialize_str(BoundedStringVisitor(PhantomData))
    }
}

fn deserialize_bounded_string<'de, D, const MAX_BYTES: usize>(
    deserializer: D,
) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    BoundedString::<MAX_BYTES>::deserialize(deserializer).map(|value| value.0)
}

fn deserialize_optional_bounded_string<'de, D, const MAX_BYTES: usize>(
    deserializer: D,
) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<BoundedString<MAX_BYTES>>::deserialize(deserializer)
        .map(|value| value.map(|value| value.0))
}

fn deserialize_operator_note_body<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_bounded_string::<D, MAX_OPERATOR_NOTE_BODY_BYTES>(deserializer)
}

fn deserialize_operator_note_due_at<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_optional_bounded_string::<D, MAX_OPERATOR_NOTE_DUE_TIMESTAMP_BYTES>(deserializer)
}

fn deserialize_operator_note_context_id<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_optional_bounded_string::<D, MAX_OPERATOR_NOTE_CONTEXT_ID_BYTES>(deserializer)
}

fn deserialize_operator_note_subject<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_optional_bounded_string::<D, MAX_OPERATOR_NOTE_SUBJECT_BYTES>(deserializer)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OperatorNoteFilter {
    Open,
    Completed,
    All,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperatorNote {
    pub id: String,
    pub body: String,
    pub due_at_utc: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    pub notification_attempted_at: Option<String>,
    pub contact_id: Option<String>,
    pub call_record_id: Option<String>,
    pub account_id: Option<String>,
    pub subject_name: Option<String>,
    pub subject_number: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperatorNotePayload {
    #[serde(deserialize_with = "deserialize_operator_note_body")]
    pub body: String,
    #[serde(default, deserialize_with = "deserialize_operator_note_due_at")]
    pub due_at_utc: Option<String>,
    #[serde(default, deserialize_with = "deserialize_operator_note_context_id")]
    pub contact_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_operator_note_context_id")]
    pub call_record_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_operator_note_context_id")]
    pub account_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_operator_note_subject")]
    pub subject_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_operator_note_subject")]
    pub subject_number: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct OperatorNoteContext {
    #[serde(default, deserialize_with = "deserialize_operator_note_context_id")]
    pub contact_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_operator_note_context_id")]
    pub call_record_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_operator_note_context_id")]
    pub account_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_operator_note_subject")]
    pub subject_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_operator_note_subject")]
    pub subject_number: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperatorNoteSummary {
    pub open_count: u32,
    pub due_count: u32,
    pub completed_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperatorReminderDueEvent {
    pub count: u32,
}

// ─── Settings ─────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
    Rose,
    #[default]
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum DtmfMethod {
    #[default]
    Auto,
    Rfc2833,
    SipInfo,
    Inband,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum RecordingFormat {
    Mp3,
    #[default]
    Wav,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AutoAnswerMode {
    #[default]
    Off,
    Button,
    Always,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum CallForwardingMode {
    #[default]
    No,
    Always,
    Busy,
    NoAnswer,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum DenyIncomingMode {
    #[default]
    No,
    Button,
    Always,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum DefaultListAction {
    #[default]
    Default,
    Call,
    Chat,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum UpdateInterval {
    #[default]
    Never,
    Daily,
    Weekly,
    Monthly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    // General
    pub single_call_mode: bool,
    pub theme: Theme,
    pub language: String,
    pub start_minimized: bool,
    pub always_on_top: bool,
    pub run_at_startup: bool,
    pub check_updates: UpdateInterval,
    #[serde(default = "default_time_format")]
    pub time_format: String,
    #[serde(default = "default_history_show_date")]
    pub history_show_date: bool,

    // Audio Devices
    pub audio_ring_device: String,
    pub audio_output_device: String,
    pub audio_input_device: String,
    pub mic_amplification: bool,
    pub sw_level_adjustment: bool,
    pub volume_ring: f32,
    pub volume_output: f32,
    #[serde(default = "default_microphone_volume")]
    pub volume_input: f32,

    // Codecs
    pub audio_codecs: String,
    pub vad: bool,
    pub ec: bool,
    pub force_codec: bool,
    pub opus_stereo: bool,

    // Ringtone
    pub ringtone: String,

    // Recording
    pub recording_path: String,
    pub recording_format: RecordingFormat,
    pub auto_recording: bool,
    pub recording_button: bool,

    // DTMF & Call Handling
    pub dtmf_method: DtmfMethod,
    pub auto_answer: AutoAnswerMode,
    pub auto_answer_delay: u32,
    #[serde(default = "default_answer_hotkey")]
    pub answer_hotkey: String,
    pub do_not_disturb: bool,
    pub call_waiting: bool,
    pub call_forwarding: CallForwardingMode,
    pub forwarding_number: String,
    pub forwarding_delay: u32,
    pub deny_incoming: DenyIncomingMode,

    // Notifications & Sounds
    pub enable_notifications: bool,
    pub enable_sounds: bool,
    pub bring_to_front_on_incoming: bool,
    pub random_popup_position: bool,

    // Network
    pub source_port: u16,
    pub rport: bool,
    pub rtp_port_min: u16,
    pub rtp_port_max: u16,
    pub dns_srv: bool,
    pub nameserver: String,
    pub enable_stun: bool,
    pub stun_server: String,
    pub handle_ip_changes: bool,

    // Security
    pub enable_srtp: bool,

    // Misc
    pub handle_media_buttons: bool,
    pub headset_support: bool,
    pub enable_log_file: bool,
    pub enable_local_account: bool,
    pub disable_messaging: bool,
    pub multi_monitor_support: bool,
    pub send_crash_report: bool,
    pub local_dtmf: bool,
    pub users_directory: String,
    pub default_list_action: DefaultListAction,

    // Feature Codes
    pub feature_code_pickup: String,
    pub feature_code_blind_transfer: String,
    pub feature_code_attended_transfer: String,
    pub enable_feature_code_pickup: bool,
    pub enable_feature_code_blind_transfer: bool,
    pub enable_feature_code_attended_transfer: bool,

    // Selected account
    #[serde(default)]
    pub selected_account_id: String,

    // Video
    #[serde(default)]
    pub video_capture_device: String,
    pub video_codec: String,
    pub video_h264: bool,
    pub video_h263: bool,
    pub video_vp8: bool,
    pub video_vp9: bool,
    pub video_bitrate: u32,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            // Default: single-call mode enabled.
            single_call_mode: true,
            theme: Theme::System,
            language: "en".to_string(),
            start_minimized: false,
            always_on_top: false,
            run_at_startup: false,
            // Default: check for updates weekly.
            check_updates: UpdateInterval::Weekly,
            time_format: "24h".to_string(),
            history_show_date: true,
            audio_ring_device: String::new(),
            audio_output_device: String::new(),
            audio_input_device: String::new(),
            mic_amplification: false,
            sw_level_adjustment: false,
            volume_ring: 1.0,
            volume_output: 1.0,
            volume_input: DEFAULT_MICROPHONE_VOLUME,
            audio_codecs: DEFAULT_AUDIO_CODECS.to_string(),
            vad: false,
            ec: true,
            force_codec: false,
            opus_stereo: false,
            ringtone: String::new(),
            recording_path: String::new(),
            recording_format: RecordingFormat::Wav,
            auto_recording: false,
            // Default: recording control button enabled.
            recording_button: true,
            dtmf_method: DtmfMethod::Auto,
            // Safe default: users must explicitly enable auto-answer.
            auto_answer: AutoAnswerMode::Off,
            auto_answer_delay: 0,
            answer_hotkey: DEFAULT_ANSWER_HOTKEY.to_string(),
            do_not_disturb: false,
            call_waiting: true,
            call_forwarding: CallForwardingMode::No,
            forwarding_number: String::new(),
            forwarding_delay: 20,
            // Default: deny-incoming controlled by the UI button.
            deny_incoming: DenyIncomingMode::Button,
            enable_notifications: true,
            enable_sounds: true,
            bring_to_front_on_incoming: true,
            random_popup_position: false,
            source_port: 0,
            rport: true,
            // Default: RTP ports 0-0 (OS-assigned ephemeral ports).
            rtp_port_min: 0,
            rtp_port_max: 0,
            dns_srv: false,
            nameserver: String::new(),
            enable_stun: false,
            stun_server: String::new(),
            handle_ip_changes: true,
            enable_srtp: false,
            // Default: media button handling disabled.
            handle_media_buttons: false,
            headset_support: false,
            // Default: file logging disabled.
            enable_log_file: false,
            enable_local_account: false,
            disable_messaging: false,
            multi_monitor_support: false,
            // No telemetry/crash upload exists in the Windows alpha.
            send_crash_report: false,
            local_dtmf: true,
            users_directory: String::new(),
            default_list_action: DefaultListAction::Default,
            feature_code_pickup: String::new(),
            feature_code_blind_transfer: String::new(),
            feature_code_attended_transfer: String::new(),
            enable_feature_code_pickup: false,
            enable_feature_code_blind_transfer: false,
            enable_feature_code_attended_transfer: false,
            selected_account_id: String::new(),
            video_capture_device: String::new(),
            video_codec: String::new(),
            video_h264: false,
            video_h263: false,
            video_vp8: false,
            video_vp9: false,
            video_bitrate: 256,
        }
    }
}

fn default_time_format() -> String {
    "24h".to_string()
}

fn default_history_show_date() -> bool {
    true
}

fn default_microphone_volume() -> f32 {
    DEFAULT_MICROPHONE_VOLUME
}

fn default_answer_hotkey() -> String {
    DEFAULT_ANSWER_HOTKEY.to_string()
}

// ─── Audio Device ─────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_input: bool,
    pub is_output: bool,
    pub is_default: bool,
}

// ─── Event payloads emitted to frontend ───────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallStateEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_error: Option<CallMediaError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_security: Option<CallMediaSecurity>,
    pub call_id: u32,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_video_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_offered_video: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_negotiated: Option<bool>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CallMediaError {
    SecureAudioNegotiationFailed,
}

/// Negotiated on the current call leg. No value means no confirmed media.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CallMediaSecurity {
    UdpRtp,
    TcpRtp,
    TlsRtp,
    TlsSrtp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingCallEvent {
    pub call_id: u32,
    pub remote_number: String,
    pub remote_name: String,
    pub remote_uri: String,
    #[serde(default)]
    pub remote_offered_video: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegStatusEvent {
    pub account_id: String,
    pub status: String,
    pub message: String,
}

// ─── Messaging (SIP MESSAGE) ──────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MessageDirection {
    Outgoing,
    Incoming,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    #[default]
    Pending,
    Sent,
    Delivered,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub thread_id: String,
    pub remote_number: String,
    pub remote_name: String,
    pub direction: MessageDirection,
    pub content: String,
    pub timestamp: String,
    pub status: MessageStatus,
    pub account_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePayload {
    pub remote_number: String,
    pub content: String,
    pub account_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageThread {
    pub id: String,
    pub remote_number: String,
    pub remote_name: String,
    pub last_message: String,
    pub last_timestamp: String,
    pub unread_count: u32,
    pub account_id: String,
}

// ─── Conference ───────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ConferenceParticipant {
    pub call_id: u32,
    pub remote_number: String,
    pub remote_name: String,
    pub is_muted: bool,
    pub joined_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct Conference {
    pub id: String,
    pub participants: Vec<ConferenceParticipant>,
    pub started_at: String,
    pub is_recording: bool,
}

// ─── Message Events ───────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingMessageEvent {
    pub id: String,
    pub remote_number: String,
    pub remote_name: String,
    pub content: String,
    pub timestamp: String,
    pub account_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct MessageStatusEvent {
    pub id: String,
    pub status: MessageStatus,
}

// ─── TS ⇔ Rust contract tests (R1 / TD-11) ────────────────
//
// These tests load the shared JSON fixtures in `tests/contract/` (also
// consumed by `src/types/contract.test.ts`) and assert that each Rust model
// round-trips to byte-equivalent JSON. Any serde `rename`, field add/remove,
// or enum-variant rename on the Rust side changes the serialized shape and
// breaks this test. The mirrored Vitest test guards the TypeScript side.
#[cfg(test)]
mod contract_tests {
    use super::*;
    use serde::de::DeserializeOwned;

    fn fixture(name: &str) -> serde_json::Value {
        let path = format!("{}/../tests/contract/{}", env!("CARGO_MANIFEST_DIR"), name);
        let raw = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read fixture {path}: {e}"));
        serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("fixture {path} is not valid JSON: {e}"))
    }

    /// Deserialize the fixture into `T`, re-serialize, and assert the JSON is
    /// semantically identical to the fixture (key order is ignored because
    /// `serde_json::Value` compares structurally).
    fn assert_round_trip<T>(name: &str)
    where
        T: Serialize + DeserializeOwned,
    {
        let expected = fixture(name);
        let model: T = serde_json::from_value(expected.clone())
            .unwrap_or_else(|e| panic!("fixture {name} did not deserialize into model: {e}"));
        let actual = serde_json::to_value(&model)
            .unwrap_or_else(|e| panic!("model for {name} did not serialize: {e}"));
        assert_eq!(
            actual, expected,
            "contract drift for {name}: serialized JSON differs from fixture"
        );
    }

    #[test]
    fn account_contract() {
        assert_round_trip::<Account>("account.json");
    }

    #[test]
    fn sip_transport_contract() {
        let values = fixture("sip_transports.json");
        let transports = [
            Transport::Udp,
            Transport::Tcp,
            Transport::UdpTcp,
            Transport::Tls,
        ];
        let media = [
            CallMediaSecurity::UdpRtp,
            CallMediaSecurity::TcpRtp,
            CallMediaSecurity::TlsRtp,
            CallMediaSecurity::TlsSrtp,
        ];
        assert_eq!(values["transports"], serde_json::json!(transports));
        assert_eq!(values["mediaSecurity"], serde_json::json!(media));
        assert_eq!(Transport::default(), Transport::Udp);
        for value in values["transports"].as_array().unwrap() {
            let mut payload = fixture("account_payload.json");
            payload["transport"] = value.clone();
            let parsed: AccountPayload = serde_json::from_value(payload).unwrap();
            assert_eq!(&serde_json::json!(parsed.transport), value);
        }
    }

    #[test]
    fn account_payload_contract() {
        assert_round_trip::<AccountPayload>("account_payload.json");
    }

    #[test]
    fn legacy_account_without_dialing_prefix_defaults_to_empty() {
        let mut legacy = fixture("account.json");
        legacy
            .as_object_mut()
            .expect("account fixture must be an object")
            .remove("dialingPrefix");

        let account: Account =
            serde_json::from_value(legacy).expect("legacy account must remain deserializable");

        assert!(account.dialing_prefix.is_empty());
    }

    #[test]
    fn legacy_account_payload_without_dialing_prefix_defaults_to_empty() {
        let mut legacy = fixture("account.json");
        let fields = legacy
            .as_object_mut()
            .expect("account fixture must be an object");
        for field in ["id", "hasPassword", "dialingPrefix", "registrationStatus"] {
            fields.remove(field);
        }

        let payload: AccountPayload = serde_json::from_value(legacy)
            .expect("legacy account payload must remain deserializable");

        assert!(payload.dialing_prefix.is_empty());
    }

    #[test]
    fn active_call_contract() {
        assert_round_trip::<ActiveCall>("active_call.json");
        assert_round_trip::<Vec<CallStateEvent>>("call_state_events.json");
    }

    #[test]
    fn desktop_reliability_contracts() {
        assert_round_trip::<AnswerAudioPreferences>("answer_audio_preferences.json");
        for invalid in [
            serde_json::json!({"microphoneMuted":true}),
            serde_json::json!({"microphoneMuted":0, "speakerMuted":false}),
            serde_json::json!({"microphoneMuted":true, "speakerMuted":false, "txEnabled":true}),
        ] {
            assert!(serde_json::from_value::<AnswerAudioPreferences>(invalid).is_err());
        }
        assert_round_trip::<Vec<HangupTrigger>>("hangup_triggers.json");
        assert_round_trip::<CallPopupPlacementRequest>("call_popup_placement_request.json");
        assert_round_trip::<Vec<Option<PopupPhysicalPosition>>>("call_popup_placements.json");
        assert_round_trip::<Vec<CallPopupLifecycleStatus>>("call_popup_lifecycle_statuses.json");
        assert_round_trip::<crate::commands::data::ImportContactsResult>(
            "import_contacts_result.json",
        );
        assert_round_trip::<Vec<RegistrationStatusSimple>>("registration_statuses.json");
        assert_round_trip::<CallRecord>("call_record_declined.json");
        let mut legacy = fixture("active_call.json");
        legacy.as_object_mut().unwrap().remove("mediaSecurity");
        assert!(serde_json::from_value::<ActiveCall>(legacy.clone())
            .unwrap()
            .media_security
            .is_none());
        legacy.as_object_mut().unwrap().remove("remoteMediaStarted");
        assert!(
            !serde_json::from_value::<ActiveCall>(legacy)
                .unwrap()
                .remote_media_started
        );
        let mut invalid = fixture("call_popup_placement_request.json");
        invalid["kind"] = serde_json::json!("otherWindow");
        assert!(serde_json::from_value::<CallPopupPlacementRequest>(invalid).is_err());
    }

    #[test]
    fn incoming_call_status_contract() {
        assert_round_trip::<IncomingCallStatus>("incoming_call_status.json");
    }

    #[test]
    fn call_record_contract() {
        assert_round_trip::<CallRecord>("call_record.json");
    }

    #[test]
    fn completed_call_report_contract() {
        assert_round_trip::<CompletedCallReport>("completed_call_report.json");
    }

    #[test]
    fn call_quality_diagnostics_contract() {
        assert_round_trip::<CallQualityDiagnostics>("call_quality_diagnostics.json");
    }

    #[test]
    fn contact_contract() {
        assert_round_trip::<Contact>("contact.json");
    }

    #[test]
    fn transfer_payload_contract() {
        assert_round_trip::<TransferPayload>("transfer_payload.json");
    }

    #[test]
    fn incoming_redirect_payload_contract() {
        assert_round_trip::<IncomingRedirectPayload>("incoming_redirect_payload.json");
    }

    #[test]
    fn my_day_contract() {
        assert_round_trip::<MyDayQuery>("my_day_query.json");
        assert_round_trip::<MyDaySummary>("my_day_summary.json");
        let ranges = [
            MyDayRange::Today,
            MyDayRange::Yesterday,
            MyDayRange::Last7,
            MyDayRange::Last30,
        ];
        assert_eq!(
            serde_json::to_value(ranges).unwrap(),
            fixture("my_day_ranges.json")
        );
    }

    #[test]
    fn operator_note_contract() {
        assert_round_trip::<OperatorNote>("operator_note.json");
    }

    #[test]
    fn operator_note_payload_contract() {
        assert_round_trip::<OperatorNotePayload>("operator_note_payload.json");
    }

    #[test]
    fn operator_note_context_contract() {
        assert_round_trip::<OperatorNoteContext>("operator_note_context.json");
        assert_round_trip::<OperatorNoteContext>("operator_note_context_nulls.json");
    }

    #[test]
    fn operator_note_summary_contract() {
        assert_round_trip::<OperatorNoteSummary>("operator_note_summary.json");
    }

    #[test]
    fn operator_reminder_due_event_contract() {
        assert_round_trip::<OperatorReminderDueEvent>("operator_reminder_due_event.json");
    }
}

#[cfg(test)]
mod operator_note_deserialization_tests {
    use super::*;

    fn minimal_payload_json(body: &str) -> serde_json::Value {
        serde_json::json!({
            "body": body,
            "dueAtUtc": null,
            "contactId": null,
            "callRecordId": null,
            "accountId": null,
            "subjectName": null,
            "subjectNumber": null
        })
    }

    #[test]
    fn operator_note_payload_rejects_body_over_raw_utf8_byte_limit() {
        let oversized = "a".repeat(MAX_OPERATOR_NOTE_BODY_BYTES + 1);
        assert!(
            serde_json::from_value::<OperatorNotePayload>(minimal_payload_json(&oversized))
                .is_err()
        );
    }

    #[test]
    fn operator_note_payload_accepts_exact_multibyte_boundary() {
        let exact = "\u{1f642}".repeat(MAX_OPERATOR_NOTE_BODY_BYTES / 4);
        let payload =
            serde_json::from_value::<OperatorNotePayload>(minimal_payload_json(&exact)).unwrap();
        assert_eq!(payload.body.len(), MAX_OPERATOR_NOTE_BODY_BYTES);

        let oversized = format!("{exact}\u{1f642}");
        assert!(
            serde_json::from_value::<OperatorNotePayload>(minimal_payload_json(&oversized))
                .is_err()
        );
    }

    #[test]
    fn operator_note_context_rejects_oversized_optional_fields_before_command_validation() {
        for field in [
            "contactId",
            "callRecordId",
            "accountId",
            "subjectName",
            "subjectNumber",
        ] {
            let mut context = serde_json::json!({});
            let max = if field.ends_with("Id") {
                MAX_OPERATOR_NOTE_CONTEXT_ID_BYTES
            } else {
                MAX_OPERATOR_NOTE_SUBJECT_BYTES
            };
            context[field] = serde_json::Value::String("x".repeat(max + 1));
            assert!(
                serde_json::from_value::<OperatorNoteContext>(context).is_err(),
                "{field} must reject an oversized value"
            );
        }
    }

    #[test]
    fn operator_note_optional_fields_remain_backward_compatible_when_omitted() {
        let payload: OperatorNotePayload =
            serde_json::from_value(serde_json::json!({ "body": "Synthetic note" })).unwrap();
        assert_eq!(payload.due_at_utc, None);
        assert_eq!(payload.contact_id, None);
        assert_eq!(payload.call_record_id, None);
        assert_eq!(payload.account_id, None);
        assert_eq!(payload.subject_name, None);
        assert_eq!(payload.subject_number, None);
    }
}

#[cfg(test)]
mod settings_default_tests {
    use super::*;

    #[test]
    fn answer_hotkey_defaults_to_f2() {
        let defaults = AppSettings::default();
        assert_eq!(defaults.answer_hotkey, DEFAULT_ANSWER_HOTKEY);
    }

    #[test]
    fn missing_answer_hotkey_preserves_other_settings() {
        let defaults = AppSettings::default();
        let mut legacy_json = serde_json::to_value(&defaults).unwrap();
        let legacy_object = legacy_json.as_object_mut().unwrap();
        legacy_object.remove("answerHotkey");
        legacy_object.insert("alwaysOnTop".to_string(), serde_json::json!(true));

        let recovered: AppSettings = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(recovered.answer_hotkey, DEFAULT_ANSWER_HOTKEY);
        assert!(recovered.always_on_top);
    }

    #[test]
    fn microphone_default_applies_only_when_saved_field_is_absent() {
        let defaults = AppSettings::default();
        assert_eq!(defaults.volume_input, DEFAULT_MICROPHONE_VOLUME);
        assert!(!defaults.mic_amplification);

        let mut legacy_json = serde_json::to_value(&defaults).unwrap();
        legacy_json.as_object_mut().unwrap().remove("volumeInput");
        let recovered: AppSettings = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(recovered.volume_input, DEFAULT_MICROPHONE_VOLUME);

        let mut saved_json = serde_json::to_value(&defaults).unwrap();
        let saved = saved_json.as_object_mut().unwrap();
        saved.insert("volumeInput".to_string(), serde_json::json!(0.93));
        saved.insert("micAmplification".to_string(), serde_json::json!(true));
        let restored: AppSettings = serde_json::from_value(saved_json).unwrap();
        assert!((restored.volume_input - 0.93).abs() < f32::EPSILON);
        assert!(restored.mic_amplification);
    }
}
