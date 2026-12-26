//! Per-call SDES-SRTP protection for the two audio UDP workers.
//! The device callbacks never access the keys, contexts or their locks.

use std::sync::OnceLock;

use parking_lot::Mutex;
use webrtc_srtp::{
    context::Context, option::srtp_replay_protection, protection_profile::ProtectionProfile,
};
use zeroize::Zeroizing;

const PROFILE: ProtectionProfile = ProtectionProfile::Aes128CmHmacSha1_80;
const KEY_LEN: usize = 16;
pub(super) const TAG_LEN: usize = 10;
const REPLAY_WINDOW: usize = 128;
const MAX_RX_SOURCES: usize = 8;

type KeyAndSalt = [u8; 30];

/// Mode is fixed before spawning either worker. In required mode an empty
/// slot means the offer/answer exchange has not granted access to media.
pub(super) struct MediaSecurity {
    secure: Option<OnceLock<SessionKeys>>,
}

struct SessionKeys {
    local: Zeroizing<KeyAndSalt>,
    remote: Zeroizing<KeyAndSalt>,
    // Each lock has a single worker. TX and RX never wait on one another.
    sender: Mutex<Context>,
    receivers: Mutex<Vec<(u32, Context)>>,
}

fn new_context(key: &KeyAndSalt, receive: bool) -> Result<Context, String> {
    let replay = receive.then(|| srtp_replay_protection(REPLAY_WINDOW));
    Context::new(&key[..KEY_LEN], &key[KEY_LEN..], PROFILE, replay, None)
        .map_err(|_| "Could not initialize SRTP".to_owned())
}

impl MediaSecurity {
    pub(super) fn new(required: bool) -> Self {
        Self {
            secure: required.then(OnceLock::new),
        }
    }

    pub(super) fn required(&self) -> bool {
        self.secure.is_some()
    }

    pub(super) fn ready(&self) -> bool {
        self.secure.as_ref().is_none_or(|slot| slot.get().is_some())
    }

    pub(super) fn install(&self, local: &KeyAndSalt, remote: &KeyAndSalt) -> Result<(), String> {
        let slot = self.secure.as_ref().ok_or("SRTP was not negotiated")?;
        if local[..KEY_LEN] == remote[..KEY_LEN] {
            return Err("SRTP requires independent directional keys".into());
        }
        if slot.get().is_none() {
            let keys = SessionKeys {
                local: Zeroizing::new(*local),
                remote: Zeroizing::new(*remote),
                sender: Mutex::new(new_context(local, false)?),
                receivers: Mutex::new(Vec::with_capacity(MAX_RX_SOURCES)),
            };
            // If concurrent answers race, validate against the winner below.
            let _ = slot.set(keys);
        }
        // Retransmissions must preserve the packet index and replay window.
        let keys = slot.get().ok_or("SRTP unavailable")?;
        if *keys.local != *local || *keys.remote != *remote {
            return Err("Changing SRTP keys during a call is unsupported".into());
        }
        Ok(())
    }

    /// The caller provides room for the authentication tag. Only the
    /// returned prefix may be sent, and no packet may be sent on error.
    pub(super) fn protect(&self, packet: &mut [u8], len: usize) -> Option<usize> {
        let plaintext = packet.get(..len)?;
        let Some(slot) = &self.secure else {
            return Some(len);
        };
        if packet.len() - len < TAG_LEN {
            return None;
        }
        let sealed = slot.get()?.sender.lock().encrypt_rtp(plaintext).ok()?;
        packet.get_mut(..sealed.len())?.copy_from_slice(&sealed);
        Some(sealed.len())
    }

    /// Run after the address allowlist, before RTP source learning, payload
    /// diagnostics, jitter processing or notifications.
    pub(super) fn unprotect(&self, packet: &mut [u8]) -> Option<usize> {
        let Some(slot) = &self.secure else {
            return Some(packet.len());
        };
        let keys = slot.get()?;
        if packet.len() < 12 + TAG_LEN || packet[0] >> 6 != 2 || (200..=205).contains(&packet[1]) {
            return None;
        }
        let ssrc = u32::from_be_bytes(packet[8..12].try_into().ok()?);
        let mut receivers = keys.receivers.lock();
        let clear = if let Some((_, receiver)) = receivers.iter_mut().find(|(id, _)| *id == ssrc) {
            receiver.decrypt_rtp(packet).ok()?
        } else {
            // Context remembers SSRCs even on failed authentication. Isolate
            // first packets until authenticated, then retain bounded state.
            // Never evict an old source and reopen its replay window.
            if receivers.len() == MAX_RX_SOURCES {
                return None;
            }
            let mut receiver = new_context(&keys.remote, true).ok()?;
            let clear = receiver.decrypt_rtp(packet).ok()?;
            receivers.push((ssrc, receiver));
            clear
        };
        packet.get_mut(..clear.len())?.copy_from_slice(&clear);
        Some(clear.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: KeyAndSalt = [0x11; 30];
    const REMOTE: KeyAndSalt = [0x22; 30];
    const FRAME_LEN: usize = 12 + 160;
    type Frame = [u8; FRAME_LEN + TAG_LEN];

    fn peers() -> (MediaSecurity, MediaSecurity) {
        let sender = MediaSecurity::new(true);
        sender.install(&LOCAL, &REMOTE).unwrap();
        let receiver = MediaSecurity::new(true);
        receiver.install(&REMOTE, &LOCAL).unwrap();
        (sender, receiver)
    }

    fn frame(ssrc: u32, sequence: u16) -> Frame {
        let mut packet = [0; FRAME_LEN + TAG_LEN];
        packet[0] = 0x80;
        packet[1] = 8;
        packet[2..4].copy_from_slice(&sequence.to_be_bytes());
        packet[4..8].copy_from_slice(&(u32::from(sequence) * 160).to_be_bytes());
        packet[8..12].copy_from_slice(&ssrc.to_be_bytes());
        packet[12..FRAME_LEN].fill(0xd5);
        packet
    }

    fn sealed(sender: &MediaSecurity, ssrc: u32, sequence: u16) -> Frame {
        let mut packet = frame(ssrc, sequence);
        assert_eq!(
            sender.protect(&mut packet, FRAME_LEN),
            Some(FRAME_LEN + TAG_LEN)
        );
        packet
    }

    #[test]
    fn mode_is_fixed_and_required_media_stays_closed_until_key_installation() {
        let mut packet = frame(13, 10);
        let plain = MediaSecurity::new(false);
        assert!(plain.ready());
        assert!(plain.install(&LOCAL, &REMOTE).is_err());
        assert_eq!(plain.protect(&mut packet, FRAME_LEN), Some(FRAME_LEN));
        assert_eq!(plain.unprotect(&mut packet[..FRAME_LEN]), Some(FRAME_LEN));
        assert_eq!(packet, frame(13, 10));

        let secure = MediaSecurity::new(true);
        assert!(secure.install(&LOCAL, &LOCAL).is_err());
        assert!(!secure.ready());
        assert_eq!(secure.protect(&mut packet, FRAME_LEN), None);
        assert_eq!(secure.unprotect(&mut packet), None);
        secure.install(&LOCAL, &REMOTE).unwrap();
        assert!(secure.ready());
        assert_eq!(secure.protect(&mut packet[..FRAME_LEN], FRAME_LEN), None);
        assert_eq!(secure.unprotect(&mut packet[..FRAME_LEN]), None);
        assert_eq!(secure.unprotect(&mut packet[..12]), None);
    }

    #[test]
    fn authenticates_header_payload_and_tag_before_accepting_a_sequence() {
        let (sender, receiver) = peers();
        let encrypted = sealed(&sender, 42, 77);
        let plain = frame(42, 77);
        assert_eq!(&encrypted[..12], &plain[..12]);
        assert_ne!(&encrypted[12..FRAME_LEN], &plain[12..FRAME_LEN]);
        // Opposite-direction key cannot open this packet.
        let mut reflected = encrypted;
        assert_eq!(sender.unprotect(&mut reflected), None);
        for index in [1, 4, 8, 32, FRAME_LEN] {
            let mut bad = encrypted;
            bad[index] ^= 1;
            assert_eq!(receiver.unprotect(&mut bad), None);
        }
        let mut opened = encrypted;
        assert_eq!(receiver.unprotect(&mut opened), Some(FRAME_LEN));
        assert_eq!(&opened[..FRAME_LEN], &plain[..FRAME_LEN]);

        receiver.install(&REMOTE, &LOCAL).unwrap();
        assert!(receiver.install(&REMOTE, &[0x33; 30]).is_err());
        assert!(receiver.install(&[0x33; 30], &LOCAL).is_err());
        let mut replay = encrypted;
        assert_eq!(receiver.unprotect(&mut replay), None);
        assert_eq!(
            receiver.unprotect(&mut sealed(&sender, 42, 78)),
            Some(FRAME_LEN)
        );
    }

    #[test]
    fn rollover_accepts_reordered_audio_once_and_retains_each_sources_state() {
        let (sender, receiver) = peers();
        let mut first = sealed(&sender, 5, 65534);
        let mut late = sealed(&sender, 5, 65535);
        let mut replay = late;
        let mut rolled = sealed(&sender, 5, 0);
        assert_eq!(receiver.unprotect(&mut first), Some(FRAME_LEN));
        assert_eq!(receiver.unprotect(&mut rolled), Some(FRAME_LEN));
        assert_eq!(
            receiver.unprotect(&mut sealed(&sender, 6, 0)),
            Some(FRAME_LEN)
        );
        assert_eq!(receiver.unprotect(&mut late), Some(FRAME_LEN));
        assert_eq!(receiver.unprotect(&mut replay), None);
        sender.install(&LOCAL, &REMOTE).unwrap();
        assert_eq!(
            receiver.unprotect(&mut sealed(&sender, 5, 1)),
            Some(FRAME_LEN)
        );
    }

    #[test]
    fn forged_sources_cannot_exhaust_the_bounded_set_of_authenticated_sources() {
        let (sender, receiver) = peers();
        for source in 100..100 + 2 * MAX_RX_SOURCES as u32 {
            assert_eq!(receiver.unprotect(&mut frame(source, 1)), None);
        }
        for source in 0..MAX_RX_SOURCES as u32 {
            assert_eq!(
                receiver.unprotect(&mut sealed(&sender, source, 1)),
                Some(FRAME_LEN)
            );
        }
        assert_eq!(receiver.unprotect(&mut sealed(&sender, 900, 1)), None);
        assert_eq!(
            receiver.unprotect(&mut sealed(&sender, 0, 2)),
            Some(FRAME_LEN)
        );
    }
}
