# ADR-0007: Verified SIP TLS and required SDES-SRTP

- Status: Proposed
- Date: 2026-12-26
- Owners: Calltrix maintainers
- Related: [ADR-0001](0001-windows-first-alpha-capabilities.md),
  [proposed credential binding](0004-versioned-keychain-credential-references.md),
  [compatibility matrix](../COMPATIBILITY_MATRIX.md)

## Context

ADR-0001 limits the Windows alpha to IPv4 UDP SIP and plain G.711 RTP.
Users need a straightforward way to configure a PBX that requires TLS
and encrypted audio. Successful registration alone cannot establish
whether that PBX can negotiate encrypted media. This proposal amends the
signaling and audio security scope of ADR-0001. Release approval and
real PBX validation remain pending.

## Decision

The published v0.1.0 editor defaults to TLS with required SRTP.
The next development build retains both TLS options and starts new
accounts on UDP with plain RTP. It also offers TCP and size-based
UDP + TCP with plain RTP. See the [connection rules](../COMPATIBILITY_MATRIX.md#connection-setup).
Reject other combinations in Rust and preserve existing account selections.
Never retry a failed connection or call in a weaker mode.

1. Open a TLS connection directly to the configured registrar over IPv4.
   Use `tokio-rustls` with the platform verifier and the original server
   identity. Require the PBX to reuse that connection for incoming requests.
   Bind each transaction and dialog to its connection generation. Frame
   SIP messages by Content-Length and bound the I/O queues.
2. Keep SIP transaction deadlines on TLS. Omit unreliable-transport
   retries while preserving INVITE success response retransmission and
   ACK handling. Losing the connection invalidates its registration and
   dialogs. Require a fresh registration to reconnect. Until an unconfirmed
   binding expires, permit reconnection only to the same TLS identity.
3. Negotiate a single G.711 audio stream using SDES over verified TLS,
   `RTP/SAVP` and `AES_CM_128_HMAC_SHA1_80`. Secure outgoing calls wait
   for a compatible final answer before enabling either audio direction.
   Incoming TLS answers gate audio on a matching ACK on that connection,
   including when an in-dialog offer changes the remote media endpoint.
   Reject attempts to weaken protection or change keys during the call.
4. Use `webrtc-srtp` in the audio network workers. Keep separate directional
   keys and preserve packet indices and replay state across hold and resume.
   Authenticate packets before source learning or playout. Keep key handling
   and packet processing out of device callbacks.

## Alternatives Considered

- Optional encryption or fallback to UDP could leave users unaware that
  their call became unprotected. Require explicit configuration instead.
- DTLS-SRTP needs a different handshake and peer verification design.
  Limit this candidate to PBXs supporting the selected SDES profile.
- A separate inbound TLS listener would need new authentication and
  routing policies. The candidate requires connection reuse.

## Consequences

Users of compatible PBXs can select one setting for signaling and audio.
Certificate provisioning, supported crypto suites, connection reuse and
unchanged keys across re-INVITEs constrain interoperability. Secure calls
cannot play remote early announcements. The candidate generates no RTCP
or video. Provider and device testing must cover each advertised profile.

## Security And Privacy

PBXs and any intermediaries that can read SDP can access the media keys.
This protects the configured connection and audio stream without proving
end-to-end confidentiality. Treat SDP, buffered SIP messages and captured
traffic as secrets. Keep key material out of logs, persistent storage,
renderer events and diagnostics. No new Tauri permissions are required.

## Compatibility And Migration

Reuse the existing account transport and SRTP fields. Preserve existing
account values, custom ports and UDP credential bindings. Bind stored
credentials separately for TCP, mixed mode and each TLS mode. Require re-entry of a stored
password for security changes. Do not turn legacy unsupported settings
into a weaker mode. Active calls and call-state events gain an optional
`mediaSecurity` field. Missing evidence cannot produce an encrypted label.

## Validation

Run the [quality gate](../TESTING_STRATEGY.md#local-quality-gate) and
review certificate failures, stream framing, connection isolation, timers,
SDP rejection, replay protection, packet rollover, credential binding and
renderer labels. Complete the [packaged Windows checks](../COMPATIBILITY_MATRIX.md#connection-security-on-windows)
using synthetic accounts before accepting the change. Check audio quality,
latency and resource use during repeated calls with each profile.
Maintainer review is required for credentials, SIP interoperability,
media processing and the release boundary.

## Rollback

Restore the UDP-only capability guard and editor together. Preserve TLS
account values and vault entries, keep those accounts offline, and require
explicit user action to configure another profile. Do not rewrite stored
credentials to permit a downgrade. Retest existing UDP accounts and verify
that a TLS account cannot send SIP traffic after rollback.
