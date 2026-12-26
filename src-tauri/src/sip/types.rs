use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;

use tokio::sync::mpsc;

use crate::models::{CallDirection, CallState};
use crate::recording::CallRecording;
use crate::rtp::codec::CodecType;
use crate::rtp::session::RtpSession;
use crate::rtp::video_session::VideoRtpSession;

/// TLS queue acceptance cannot prove the peer received our SDP. Keep the
/// corresponding RTP transition closed until the matching dialog ACK.
pub(super) enum TlsAnswerMedia {
    Initial(super::sdp::LocalMediaPermissions),
    Reinvite(super::sdp::IncomingAudioOffer),
}

pub(super) struct SipCall {
    pub(super) call_id: u32,
    pub(super) report: super::call_report::CallReportTrace,
    pub(super) direction: CallDirection,
    pub(super) remote_uri: String,
    pub(super) remote_name: String,
    pub(super) remote_number: String,
    pub(super) remote_tag: String,
    pub(super) local_tag: String,
    pub(super) call_id_header: String,
    /// Highest locally allocated dialog CSeq. This sequence advances for
    /// every locally generated in-dialog request and is intentionally not an
    /// INVITE response correlation key.
    pub(super) local_cseq: u32,
    pub(super) incoming_invite_cseq: u32,
    /// Highest remote INVITE CSeq accepted for this dialog. The initial
    /// INVITE is included so UDP retransmissions cannot be mistaken for an
    /// in-dialog re-INVITE.
    pub(super) remote_invite_cseq: u32,
    pub(super) last_remote_bye_cseq: Option<u32>,
    /// Last response for the current incoming INVITE transaction. SIP/UDP
    /// retransmissions must receive the same response without re-running call
    /// setup or changing dialog state.
    pub(super) last_incoming_invite_response: Option<CachedInviteResponse>,
    /// Only the most recent overlapping transaction is retained. Its error
    /// response must not displace the 200 still being retransmitted for ACK.
    pub(super) last_rejected_invite_response: Option<CachedInviteResponse>,
    pub(super) pending_answer: Option<super::answer::PendingAnswer>,
    pub(super) tls_answer_media: Option<TlsAnswerMedia>,
    pub(super) completed_acks: super::completed_ack::CompletedAcks,
    pub(super) answer_cancel: Option<tokio::sync::oneshot::Sender<()>>,
    /// Local user hold policy. This is deliberately independent from the
    /// remote SDP direction: either side may hold while the other one resumes.
    pub(super) local_hold: bool,
    /// Whether the last successfully negotiated remote SDP direction places
    /// the remote side on hold (`sendonly` or `inactive`).
    pub(super) remote_hold: bool,
    /// Last successfully negotiated remote audio direction. Provisional SDP
    /// may temporarily change RTP permissions, but failures restore this
    /// committed direction.
    pub(super) remote_media_direction: &'static str,
    pub(super) pending_local_hold: Option<bool>,
    /// Current or most recently completed locally generated INVITE operation.
    /// The completed attempt remains attached until a later local INVITE
    /// replaces it so duplicate final responses cannot reapply dialog state.
    pub(super) local_invite: Option<LocalInviteOperation>,
    pub(super) hold_transaction: Option<super::hold::HoldTransaction>,
    pub(super) termination: Option<super::transaction::NonInviteTransaction>,
    pub(super) invite_provisional_received: bool,
    pub(super) terminal_retention_until: Option<Instant>,
    pub(super) history_id: String,
    pub(super) confirmed_dialog_termination_sent: bool,
    pub(super) sdp_session_id: u32,
    pub(super) sdp_session_ver: u32,
    pub(super) state: CallState,
    /// Monotonic deadline for initial call setup. The shared receive-loop
    /// sweeper owns expiry so rapid CANCEL/hangup cycles cannot accumulate
    /// detached timeout tasks.
    pub(super) setup_deadline: Option<Instant>,
    /// Exact final response used when an unanswered incoming INVITE expires.
    /// Keeping the response with the transaction also makes retransmissions
    /// deterministic after timeout.
    pub(super) setup_timeout_response: Option<String>,
    pub(super) rtp_session: Option<Arc<RtpSession>>,
    pub(super) video_rtp_session: Option<Arc<VideoRtpSession>>,
    pub(super) recording: Option<Arc<CallRecording>>,
    pub(super) started_at: Option<String>,
    pub(super) connected_at: Option<String>,
    pub(super) history_recorded: bool,
    pub(super) account_id: String,
    // Identity of the successful REGISTER that authorized this dialog.
    pub(super) registration_id: String,
    /// Branch of the incoming initial INVITE server transaction. Local
    /// re-INVITEs must never overwrite this value because incoming CANCEL
    /// matching depends on it.
    pub(super) incoming_invite_branch: Option<String>,
    pub(super) local_user: String,
    pub(super) local_domain: String,
    pub(super) remote_contact: Option<String>,
    /// Route set established by the initial dialog-forming INVITE. Entries
    /// retain their original name-addr form and URI parameters.
    pub(super) route_set: Vec<String>,
    /// At most one blind REFER transaction/subscription may be active for a
    /// dialog. Dropping the receiver cancels delivery without affecting media.
    pub(super) pending_refer: Option<PendingRefer>,
    /// Number of REFER requests accepted with 2xx in this dialog. Later
    /// implicit subscriptions require Event `id` correlation.
    pub(super) refer_subscriptions_started: u32,
    /// Last accepted REFER NOTIFY CSeq so UDP retransmissions can receive the
    /// same 200 response without reapplying transfer completion.
    pub(super) last_remote_refer_notify_cseq: Option<u32>,
    pub(super) incoming_via: Option<String>,
    pub(super) incoming_from: Option<String>,
    pub(super) incoming_to: Option<String>,
    pub(super) incoming_sdp: Option<String>,
    pub(super) audio_security: super::sdes::AudioSecurity,
    pub(super) media_error: Option<crate::models::CallMediaError>,
    pub(super) remote_addr: Option<SocketAddr>,
    pub(super) negotiated_remote_rtp_addr: Option<SocketAddr>,
    pub(super) negotiated_codec: CodecType,
    pub(super) local_video_enabled: bool,
    pub(super) remote_offered_video: bool,
    pub(super) video_negotiated: bool,
    pub(super) negotiated_video_codec: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LocalInvitePurpose {
    Initial,
    Reinvite,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct LocalInviteAttemptIdentity {
    pub(super) cseq: u32,
    pub(super) via_branch: String,
    pub(super) request_uri: String,
    pub(super) route_headers: String,
    pub(super) destination: SocketAddr,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct LocalInviteAttempt {
    pub(super) identity: LocalInviteAttemptIdentity,
    pub(super) final_response_status: Option<u16>,
}

#[derive(Clone)]
pub(super) struct LocalInviteOperation {
    pub(super) purpose: LocalInvitePurpose,
    pub(super) auth_attempts: u8,
    pub(super) offered_codecs: Vec<CodecType>,
    pub(super) attempt: LocalInviteAttempt,
    /// Only the current initial INVITE in Calling keeps the exact wire
    /// datagram. Retain its identity after that for CANCEL and late responses.
    pub(super) calling: Option<super::outgoing_invite::CallingInvite>,
}

impl LocalInviteOperation {
    pub(super) fn new(
        purpose: LocalInvitePurpose,
        offered_codecs: Vec<CodecType>,
        cseq: u32,
        via_branch: String,
        request_uri: String,
        destination: SocketAddr,
    ) -> Self {
        Self {
            purpose,
            auth_attempts: 0,
            calling: None,
            offered_codecs,
            attempt: LocalInviteAttempt {
                identity: LocalInviteAttemptIdentity {
                    cseq,
                    via_branch,
                    request_uri,
                    route_headers: String::new(),
                    destination,
                },
                final_response_status: None,
            },
        }
    }

    pub(super) fn is_pending_reinvite(&self) -> bool {
        self.purpose == LocalInvitePurpose::Reinvite && self.attempt.final_response_status.is_none()
    }

    pub(super) fn initial_cancel_attempt(&self) -> Option<&LocalInviteAttemptIdentity> {
        (self.purpose == LocalInvitePurpose::Initial).then_some(&self.attempt.identity)
    }

    pub(super) fn matches_response(&self, cseq: u32, via_branch: &str, source: SocketAddr) -> bool {
        self.attempt.identity.cseq == cseq
            && self.attempt.identity.via_branch == via_branch
            && if super::wire::is_tls(self.attempt.identity.destination) {
                self.attempt.identity.destination == source
            } else {
                self.attempt.identity.destination.ip() == source.ip()
            }
    }

    pub(super) fn replace_attempt(
        &mut self,
        cseq: u32,
        via_branch: String,
        request_uri: String,
        destination: SocketAddr,
    ) -> LocalInviteAttemptIdentity {
        let identity = LocalInviteAttemptIdentity {
            cseq,
            via_branch,
            request_uri,
            route_headers: self.attempt.identity.route_headers.clone(),
            destination,
        };
        self.calling = None;
        self.attempt = LocalInviteAttempt {
            identity: identity.clone(),
            final_response_status: None,
        };
        identity
    }
}

pub(super) fn restore_local_invite_if_matches(
    local_invite: &mut Option<LocalInviteOperation>,
    identity: &LocalInviteAttemptIdentity,
    previous: Option<LocalInviteOperation>,
) -> bool {
    if local_invite
        .as_ref()
        .is_some_and(|operation| operation.attempt.identity == *identity)
    {
        *local_invite = previous;
        true
    } else {
        false
    }
}

pub(super) struct PendingRefer {
    pub(super) cseq: u32,
    pub(super) via_branch: String,
    pub(super) peer_ip: IpAddr,
    pub(super) final_response_status: Option<u16>,
    pub(super) last_notify_cseq: Option<u32>,
    pub(super) require_event_id: bool,
    pub(super) subscription_counted: bool,
    pub(super) event_tx: mpsc::Sender<ReferEvent>,
    pub(super) pending_bye: Option<PendingBye>,
}

pub(super) struct PendingBye {
    pub(super) cseq: u32,
    pub(super) via_branch: String,
    pub(super) peer_ip: IpAddr,
    pub(super) final_response_status: Option<u16>,
    pub(super) response_tx: mpsc::Sender<DialogResponse>,
}

#[derive(Debug, Clone)]
pub(super) struct DialogResponse {
    pub(super) status: u16,
    pub(super) challenge: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) enum ReferEvent {
    Response {
        status: u16,
        challenge: Option<String>,
    },
    Notify {
        sipfrag_status: u16,
        subscription_terminated: bool,
    },
}

pub(super) struct CachedInviteResponse {
    pub(super) cseq: u32,
    pub(super) response: String,
}

impl Drop for CachedInviteResponse {
    fn drop(&mut self) {
        // A retransmitted 200 must be byte-identical, including SDES.
        zeroize::Zeroize::zeroize(&mut self.response);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct InboundMessageTransactionKey {
    pub(super) account_id: String,
    pub(super) source_ip: IpAddr,
    pub(super) via_branch: String,
    pub(super) call_id: String,
    pub(super) cseq: u32,
    pub(super) from_tag: String,
}

#[derive(Debug, Clone)]
pub(super) struct CachedMessageResponse {
    pub(super) response: String,
    pub(super) cached_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IncomingInviteDisposition {
    Retransmission,
    NewReinvite,
    InvalidDialog,
}

pub(super) fn classify_incoming_invite(
    expected_remote_tag: &str,
    expected_local_tag: &str,
    initial_cseq: u32,
    latest_remote_cseq: u32,
    request_remote_tag: &str,
    request_local_tag: &str,
    request_cseq: u32,
) -> IncomingInviteDisposition {
    if request_remote_tag.is_empty() || request_remote_tag != expected_remote_tag {
        return IncomingInviteDisposition::InvalidDialog;
    }

    if request_local_tag.is_empty() {
        return if request_cseq == initial_cseq {
            IncomingInviteDisposition::Retransmission
        } else {
            IncomingInviteDisposition::InvalidDialog
        };
    }

    if request_local_tag != expected_local_tag {
        return IncomingInviteDisposition::InvalidDialog;
    }

    if request_cseq == latest_remote_cseq && latest_remote_cseq > initial_cseq {
        IncomingInviteDisposition::Retransmission
    } else if request_cseq > latest_remote_cseq {
        IncomingInviteDisposition::NewReinvite
    } else {
        IncomingInviteDisposition::InvalidDialog
    }
}

pub(super) fn claim_ringing_state(state: &mut CallState) -> bool {
    if *state != CallState::Ringing {
        return false;
    }
    *state = CallState::Connecting;
    true
}

pub(super) fn complete_connecting_state(state: &mut CallState, next: CallState) -> bool {
    if *state != CallState::Connecting {
        return false;
    }
    *state = next;
    true
}

pub(super) fn claim_confirmed_dialog_termination(flag: &mut bool) -> bool {
    if *flag {
        return false;
    }
    *flag = true;
    true
}

pub(super) fn established_call_state(local_hold: bool, remote_hold: bool) -> CallState {
    if local_hold || remote_hold {
        CallState::OnHold
    } else {
        CallState::Connected
    }
}

pub(super) fn established_state_name(local_hold: bool, remote_hold: bool) -> &'static str {
    if local_hold || remote_hold {
        "onHold"
    } else {
        "connected"
    }
}

pub(crate) type CompletedCallHistory = (
    crate::models::CallRecord,
    crate::models::CallEndEvidence,
    Arc<crate::call_history::HistoryHandoff>,
);

#[derive(Debug)]
pub enum SipEvent {
    RemoteMediaStarted {
        call_id: u32,
    },
    CallState {
        call_id: u32,
        state: String,
        media_security: Option<crate::models::CallMediaSecurity>,
        media_error: Option<crate::models::CallMediaError>,
        completed_history: Option<Box<CompletedCallHistory>>,
        local_video_enabled: Option<bool>,
        remote_offered_video: Option<bool>,
        video_negotiated: Option<bool>,
    },
    IncomingCall {
        call_id: u32,
        remote_number: String,
        remote_name: String,
        remote_uri: String,
        remote_offered_video: bool,
    },
    RegistrationStatus {
        account_id: String,
        status: String,
        message: String,
    },
    IncomingMessage {
        message_id: String,
        registration_id: String,
        remote_number: String,
        remote_name: String,
        content: String,
        account_id: String,
        persistence_ack: tokio::sync::oneshot::Sender<bool>,
    },
    MessageDelivered {
        message_id: String,
    },
    MessageFailed {
        message_id: String,
        reason: String,
    },
}

pub(super) fn is_late_invite_response_for_disconnected_call(
    state: &CallState,
    status: u16,
) -> bool {
    matches!(state, CallState::Disconnected)
        && (matches!(status, 180 | 183) || (200..=299).contains(&status))
}

#[cfg(test)]
mod tests {
    use super::{restore_local_invite_if_matches, LocalInviteOperation, LocalInvitePurpose};
    use crate::rtp::codec::CodecType;

    fn initial_operation() -> LocalInviteOperation {
        LocalInviteOperation::new(
            LocalInvitePurpose::Initial,
            vec![CodecType::PCMU],
            41,
            "z9hG4bK-invite-1".to_string(),
            "sip:callee@pbx.example".to_string(),
            "192.0.2.10:5060".parse().unwrap(),
        )
    }

    #[test]
    fn invite_attempt_matching_requires_exact_cseq_and_branch_but_allows_port_change() {
        let operation = initial_operation();

        assert!(operation.matches_response(
            41,
            "z9hG4bK-invite-1",
            "192.0.2.10:5090".parse().unwrap()
        ));
        assert!(!operation.matches_response(
            42,
            "z9hG4bK-invite-1",
            "192.0.2.10:5060".parse().unwrap()
        ));
        assert!(!operation.matches_response(
            41,
            "z9hG4bK-invite-2",
            "192.0.2.10:5060".parse().unwrap()
        ));
        assert!(!operation.matches_response(
            41,
            "z9hG4bK-invite-1",
            "198.51.100.20:5060".parse().unwrap()
        ));
    }

    #[test]
    fn unrelated_dialog_cseq_allocation_does_not_change_invite_attempt() {
        let operation = initial_operation();
        let identity = operation.attempt.identity.clone();
        let mut local_cseq = identity.cseq;

        local_cseq += 3;

        assert_eq!(local_cseq, 44);
        assert!(operation.attempt.identity == identity);
        assert!(operation
            .initial_cancel_attempt()
            .is_some_and(|attempt| { attempt == &identity }));
    }

    #[test]
    fn auth_retry_replaces_only_attempt_and_preserves_operation_contract() {
        let mut operation = initial_operation();
        operation.auth_attempts = 1;
        let old_identity = operation.attempt.identity.clone();
        let frozen_uri = old_identity.request_uri.clone();
        let destination = old_identity.destination;

        let new_identity = operation.replace_attempt(
            42,
            "z9hG4bK-invite-2".to_string(),
            frozen_uri.clone(),
            destination,
        );

        assert_eq!(operation.purpose, LocalInvitePurpose::Initial);
        assert_eq!(operation.auth_attempts, 1);
        assert_eq!(operation.offered_codecs, vec![CodecType::PCMU]);
        assert_eq!(operation.attempt.identity.request_uri, frozen_uri);
        assert!(!operation.matches_response(
            old_identity.cseq,
            &old_identity.via_branch,
            destination
        ));
        assert!(!operation.matches_response(
            new_identity.cseq,
            &old_identity.via_branch,
            destination
        ));
        assert!(!operation.matches_response(
            old_identity.cseq,
            &new_identity.via_branch,
            destination
        ));
        assert!(operation.matches_response(
            new_identity.cseq,
            &new_identity.via_branch,
            destination
        ));
    }

    #[test]
    fn send_failure_restores_only_the_exact_attempts_predecessor() {
        let mut previous = initial_operation();
        previous.auth_attempts = 1;
        previous.attempt.final_response_status = Some(401);
        let previous_identity = previous.attempt.identity.clone();
        let destination = previous_identity.destination;
        let mut current = previous.clone();
        let current_identity = current.replace_attempt(
            42,
            "z9hG4bK-invite-2".to_string(),
            previous_identity.request_uri.clone(),
            destination,
        );
        let mut slot = Some(current);

        assert!(!restore_local_invite_if_matches(
            &mut slot,
            &previous_identity,
            Some(previous.clone())
        ));
        assert!(slot
            .as_ref()
            .is_some_and(|operation| { operation.attempt.identity == current_identity }));
        assert!(restore_local_invite_if_matches(
            &mut slot,
            &current_identity,
            Some(previous)
        ));
        let restored = slot.expect("completed challenged attempt must be restored");
        assert!(restored.attempt.identity == previous_identity);
        assert_eq!(restored.attempt.final_response_status, Some(401));
        assert_eq!(restored.auth_attempts, 1);
    }
}
