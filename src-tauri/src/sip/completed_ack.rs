//! A new authenticated INVITE or hold transaction replaces the current attempt.
//! Retain only the ACK and its correlation key for the previous final response.
//! Never replay the INVITE, repeat authentication, or revisit media negotiation.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Instant;

use super::wire::SipSocket;

use super::answer::ACK_WINDOW;
use super::call_control::ensure_complete_datagram_send;
use super::parsing::{extract_single_header, extract_tag_from_to};
use super::types::LocalInviteAttemptIdentity;
use super::SipEngine;

// Covers two complete INVITE operations with two challenges each, even when
// hold and resume follow quickly. Keep memory bounded during repeated changes.
const MAX_ACKS: usize = 8;

#[derive(Default)]
pub(super) struct CompletedAcks {
    entries: VecDeque<CompletedAck>,
    // The last local INVITE can stay current for the lifetime of the dialog.
    // Its CSeq must not start a fresh replay window once the ACK has expired.
    last_completed_cseq: Option<u32>,
}

struct CompletedAck {
    cseq: u32,
    branch: String,
    status: u16,
    remote_tag: String,
    source: SocketAddr,
    destination: SocketAddr,
    packet: String,
    expires: Instant,
}

fn send_packet(socket: &SipSocket, packet: &str, destination: SocketAddr) {
    if ensure_complete_datagram_send(
        socket.try_send_to(packet.as_bytes(), destination),
        packet.len(),
    )
    .is_err()
    {
        tracing::warn!("[SIP] INVITE ACK transport send unconfirmed");
    }
}

impl CompletedAcks {
    pub(super) fn expire(&mut self, now: Instant) {
        while self.entries.front().is_some_and(|ack| ack.expires <= now) {
            self.entries.pop_front();
        }
    }

    pub(super) fn pending(&self, now: Instant) -> bool {
        self.entries.back().is_some_and(|ack| now < ack.expires)
    }

    pub(super) fn handled(&self, cseq: u32) -> bool {
        self.last_completed_cseq == Some(cseq)
    }

    fn lookup(&self, cseq: u32, branch: &str, now: Instant) -> Option<&CompletedAck> {
        self.entries
            .iter()
            .find(|ack| ack.cseq == cseq && ack.branch == branch && now < ack.expires)
    }

    pub(super) fn send(
        &mut self,
        socket: &SipSocket,
        attempt: &LocalInviteAttemptIdentity,
        status: u16,
        source: SocketAddr,
        to: &str,
        packet: String,
    ) {
        let now = Instant::now();
        self.expire(now);
        let remote_tag = extract_tag_from_to(to);
        if let Some(ack) = self.lookup(attempt.cseq, &attempt.via_branch, now) {
            ack.replay(socket, status, source, &remote_tag);
            return;
        }
        if self.handled(attempt.cseq) {
            return;
        }
        let destination = if status < 300 {
            source
        } else {
            attempt.destination
        };
        send_packet(socket, &packet, destination);
        if remote_tag.is_empty() {
            return;
        }
        self.last_completed_cseq = Some(attempt.cseq);
        if self.entries.len() == MAX_ACKS {
            self.entries.pop_front();
        }
        self.entries.push_back(CompletedAck {
            cseq: attempt.cseq,
            branch: attempt.via_branch.clone(),
            status,
            remote_tag,
            source,
            destination,
            packet,
            expires: now + ACK_WINDOW,
        });
    }
}

impl CompletedAck {
    fn replay(&self, socket: &SipSocket, status: u16, source: SocketAddr, remote_tag: &str) {
        if self.status == status && self.source == source && self.remote_tag == remote_tag {
            send_packet(socket, &self.packet, self.destination);
        }
    }
}

impl SipEngine {
    // Called only for a validated INVITE response that no longer matches the
    // current attempt. The call owns the immutable Call-ID and local tag.
    pub(super) fn replay_completed_ack(
        &self,
        msg: &str,
        status: u16,
        source: SocketAddr,
        cseq: u32,
        branch: &str,
    ) {
        if status < 200 {
            return;
        }
        let (Some(socket), Some(call_id), Some(from), Some(to)) = (
            &self.socket,
            extract_single_header(msg, "Call-ID"),
            extract_single_header(msg, "From"),
            extract_single_header(msg, "To"),
        ) else {
            return;
        };
        let local_tag = extract_tag_from_to(from);
        let remote_tag = extract_tag_from_to(to);
        let calls = self.calls.read();
        if let Some(ack) = calls
            .values()
            .find(|call| call.call_id_header == call_id && call.local_tag == local_tag)
            .and_then(|call| call.completed_acks.lookup(cseq, branch, Instant::now()))
        {
            ack.replay(socket, status, source, &remote_tag);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sip::hold;
    use crate::sip::transaction::termination_tests::{engine, invite_response, receive};
    use crate::sip::types::{LocalInviteOperation, LocalInvitePurpose};
    use std::time::Duration;

    #[tokio::test]
    async fn old_success_replays_original_ack_during_hold_without_touching_the_new_offer() {
        let (engine, peer) = engine(true).await;
        let src = peer.local_addr().unwrap();
        let success = hold::tests::response(200, 10, "sendrecv");
        engine.handle_invite_response(&success, 200, src);
        let first = receive(&peer).await;
        assert!(first.starts_with("ACK "));
        let expires = engine.calls.read()[&1].completed_acks.entries[0].expires;
        // An immediate retransmission must use the same ACK branch too.
        engine.handle_invite_response(&success, 200, src);
        assert!(receive(&peer).await == first);
        {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            call.remote_contact = Some("<sip:changed@example.invalid>".into());
            call.pending_local_hold = Some(true);
            call.local_invite = Some(LocalInviteOperation::new(
                LocalInvitePurpose::Reinvite,
                Vec::new(),
                11,
                "z9hG4bK-replacement".into(),
                "sip:changed@example.invalid".into(),
                src,
            ));
        }
        let events = engine.pending_events.read().len();
        engine.handle_invite_response(&success, 200, src);
        assert!(receive(&peer).await == first);
        assert_eq!(events, engine.pending_events.read().len());
        {
            let calls = engine.calls.read();
            let call = &calls[&1];
            assert_eq!(call.pending_local_hold, Some(true));
            assert!(call.local_invite.as_ref().unwrap().is_pending_reinvite());
            assert_eq!(call.completed_acks.entries[0].expires, expires);
            assert_eq!(call.completed_acks.entries.len(), 1);
        }
        // Each part of the original key is mandatory, including source port.
        for mismatch in [
            success.replace("hold-test", "other-call"),
            success.replace("tag=local", "tag=other"),
            success.replace("tag=remote", "tag=other"),
            success.replace("10 INVITE", "12 INVITE"),
            success.replace("z9hG4bK-hold", "z9hG4bK-other"),
        ] {
            engine.handle_invite_response(&mismatch, 200, src);
        }
        engine.handle_invite_response(&success.replace("200 Test", "202 Test"), 202, src);
        engine.handle_invite_response(&success, 200, "127.0.0.1:1".parse().unwrap());
        engine.service_call_setups(expires);
        assert!(!engine.calls.read()[&1]
            .completed_acks
            .pending(Instant::now()));
        engine.handle_invite_response(&success, 200, src);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), receive(&peer))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn unchanged_current_attempt_cannot_restart_the_ack_window() {
        let (engine, peer) = engine(true).await;
        let src = peer.local_addr().unwrap();
        let success = hold::tests::response(200, 10, "sendrecv");
        engine.handle_invite_response(&success, 200, src);
        assert!(receive(&peer).await.starts_with("ACK "));
        let expires = engine.calls.read()[&1].completed_acks.entries[0].expires;
        engine.service_call_setups(expires);
        engine.handle_invite_response(&success, 200, src);
        assert!(!engine.calls.read()[&1]
            .completed_acks
            .pending(Instant::now()));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), receive(&peer))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn conflicting_success_after_a_final_rejection_cannot_retarget_a_closed_call() {
        let (engine, peer) = engine(true).await;
        let src = peer.local_addr().unwrap();
        engine.handle_invite_response(&invite_response(487), 487, src);
        assert!(receive(&peer).await.starts_with("ACK "));
        let conflict =
            hold::tests::response(200, 10, "sendrecv").replace("tag=remote", "tag=unrelated");
        engine.handle_invite_response(&conflict, 200, src);
        {
            let calls = engine.calls.read();
            let call = &calls[&1];
            assert!(call.remote_tag == "remote");
            assert!(call.remote_contact.is_none());
            assert!(call.termination.is_none());
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(20), receive(&peer))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn challenged_ack_cache_is_bounded_and_excludes_challenges_and_request_credentials() {
        let (engine, peer) = engine(true).await;
        let src = peer.local_addr().unwrap();
        for n in 0..=MAX_ACKS {
            let cseq = 10 + n as u32;
            let challenge = invite_response(401)
                .replace("10 INVITE", &format!("{cseq} INVITE"))
                .replace("Content-Length: 0", "WWW-Authenticate: Digest realm=\"synthetic\", nonce=\"hidden\"\r\nContent-Length: 0");
            {
                let mut calls = engine.calls.write();
                let call = calls.get_mut(&1).unwrap();
                let attempt = call.local_invite.as_mut().unwrap();
                attempt.attempt.identity.cseq = cseq;
                engine.send_invite_ack(call, &challenge, 401, src, cseq);
            }
            assert!(receive(&peer).await.starts_with("ACK "));
        }
        let calls = engine.calls.read();
        let cache = &calls[&1].completed_acks;
        assert_eq!(cache.entries.len(), MAX_ACKS);
        assert_eq!(cache.entries.front().unwrap().cseq, 11);
        for ack in &cache.entries {
            assert!(!ack.packet.contains("Authenticate"));
            assert!(!ack.packet.contains("Authorization"));
            assert!(!ack.packet.contains("hidden"));
            assert!(ack.packet.ends_with("Content-Length: 0\r\n\r\n"));
        }
        let deadline = cache.entries.back().unwrap().expires;
        assert!(cache.pending(deadline - Duration::from_millis(1)));
        assert!(!cache.pending(deadline));
    }
}
