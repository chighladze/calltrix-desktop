# ADR-0001: Windows-First Alpha Capability Boundary

- Status: Accepted
- Date: 2026-07-17
- Owners: Calltrix maintainers
- Related: [Windows alpha compatibility](../COMPATIBILITY_MATRIX.md)

## Context

Calltrix is intended to become a cross-platform open-source SIP softphone, but
the first public alpha will target Windows only. The current data models and UI
contain TCP, TLS, SRTP, ICE, proxy, video, conference, and automatic-answer
options whose runtime implementations are incomplete or do not enforce the
requested security properties.

The alpha needs a truthful, testable compatibility boundary. A hidden control
alone is not a security control because legacy configuration and direct IPC can
still reach the Rust runtime.

## Decision

The first public alpha supports:

- Windows as the sole release platform;
- IPv4 UDP SIP signaling to the configured registrar;
- plain RTP audio with G.711 PCMA/PCMU;
- manual call answer;
- SIP INFO DTMF while broader DTMF negotiation remains incomplete.

The following capabilities remain represented in backward-compatible models
but are unavailable in the alpha:

- TCP/TLS signaling;
- SRTP, ICE, and per-account STUN;
- outbound proxy routing;
- unattended automatic answer;
- video calls;
- conference mixing.

Frontend controls are hidden or presented as explicit legacy remediation.
Rust validation and command boundaries are authoritative and fail closed before
network, persistence, call-state, or media side effects.

Incoming INVITE and MESSAGE requests are accepted only for an exact registered
AOR and the resolved registrar source IP. Port variation is allowed. Providers
that originate requests from a separate SBC require a future explicit
signaling-peer allowlist; the alpha will not fall back to accepting arbitrary
sources.

Legacy account fields are preserved and are never silently converted to
UDP/plain RTP. The user must explicitly reset an unsupported account to the
alpha defaults.

## Alternatives Considered

### Keep all controls with experimental warnings

Rejected. A warning does not prevent silent downgrade and direct IPC or legacy
configuration can bypass the UI.

### Hide unsupported controls and fail closed in Rust

Selected. It is reversible, keeps the alpha scope understandable, preserves
future serialized fields, and prevents false security guarantees.

### Implement TLS, SRTP, ICE, video, and conference before alpha

Deferred. These require separate architecture, certificate/keying, replay,
threading, codec, device, provider, and interoperability work. Combining them
with alpha hardening would make review and rollback unsafe.

## Consequences

The public alpha has a smaller feature set but a more accurate security and
compatibility contract. Some providers that use separate registrar and inbound
SBC addresses will not receive incoming calls until an explicit allowlist or
proxy implementation exists.

Old accounts using unsupported fields stay visible but cannot connect until the
owner explicitly resets them. Future implementations can reuse their serialized
fields without a destructive migration.

No frontend flag may re-enable a capability by itself. Runtime implementation,
automated tests, specialist review, provider/device evidence, and compatibility
documentation must land together.

## Security And Privacy

The Rust boundary prevents TLS/SRTP requests from being silently downgraded.
Untrusted UDP sources are dropped to reduce reflection risk. Accepted inbound
traffic is restricted by registered AOR and expected peer IP, but source-IP
matching is not cryptographic authentication; unattended automatic answer
therefore remains disabled.

Queues and transaction caches used by network input must be bounded. Runtime
logs must not contain DTMF values, full SIP URIs, raw SDP, message bodies,
credentials, or authentication headers.

No new Tauri permissions, external service, telemetry, or dependency is
introduced by this decision.

## Compatibility And Migration

There is no destructive persisted-data migration and no IPC field removal.
macOS and Linux remain planned rather than supported. TCP/TLS/SRTP/ICE/proxy,
video, and conference behavior is an explicit future compatibility expansion.

Provider deployments with a distinct inbound SBC are unsupported until a
maintainer-approved trust configuration exists.

## Validation

- Unit tests cover every rejected account capability and legacy remediation.
- Synthetic SIP tests cover exact AOR and trusted-peer decisions, malformed
  MESSAGE bodies, queue bounds, timeout, and cleanup behavior.
- Frontend lint/build/tests and Rust fmt/clippy/tests pass.
- Windows installer, registration, two-way G.711 audio, manual incoming answer,
  DTMF, unsupported-account UX, and repeated-call behavior require manual
  evidence before release.

## Rollback

Frontend visibility may be restored independently if needed, but backend
fail-closed guards remain until a replacement capability has complete runtime
implementation and validation. This ADR can be superseded by a later accepted
ADR for TLS/SRTP, video, conference, trusted proxy/SBC routing, or additional
platform support.
