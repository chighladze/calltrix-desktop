# ADR-0005: Call-owned local INVITE operation and attempt identity

- Status: Proposed
- Date: 2026-09-29
- Owners: SIP maintainers
- Related: [Outgoing call coordination](../ARCHITECTURE.md#outgoing-call-coordination)

## Context

`SipCall` currently uses one mutable CSeq both as the dialog-wide local sequence and as the expected response key for an outgoing INVITE. INFO, REFER and BYE legitimately advance the dialog sequence, so a valid response to an outstanding initial INVITE or re-INVITE can stop matching. The same mutable Via branch is also used for an incoming initial INVITE server transaction and later local re-INVITEs. Authentication retry reconstructs Request-URI from mutable dialog state, and CANCEL reads mutable dialog fields instead of the exact request it cancels.

RFC 3261 separates dialog sequence state from client transaction identity. A response transaction is identified by the top Via branch and CSeq method; authentication resubmission advances CSeq; CANCEL and future non-2xx ACK handling require data from the INVITE attempt being cancelled or acknowledged.

The change must remain internal to the existing UDP SIP engine. It must not add credentials, raw SDP or message bodies to retained state or logs, and it must not absorb the broader ACK, routing, retransmission, hold timeout or CANCEL race work assigned to later tasks.

## Decision

Each `SipCall` owns three separate concepts:

1. A dialog-wide local CSeq allocator used by locally generated in-dialog requests.
2. An optional incoming initial INVITE branch used only by the incoming server transaction and CANCEL matching.
3. An optional local INVITE operation containing its purpose, bounded authentication count, offered codecs and current wire attempt.

Each local wire attempt freezes its CSeq, Via branch, Request-URI and UDP destination. It also records whether a final response has already been applied. The Request-URI remains in memory only and is never logged or serialized.

Initial INVITE, authentication retry and re-INVITE install or replace the complete attempt under the call-state write lock before sending. INFO, REFER and BYE advance only the dialog CSeq. Response processing parses an immutable response key and rechecks the exact current attempt under the mutation lock before applying provisional, final, SDP or media changes. Compatibility with current UDP peers is preserved by requiring the expected source IP while allowing a response source-port change.

Authentication retry replaces only the current attempt, uses a new branch and CSeq, and retains the challenged attempt's Request-URI plus the operation purpose and offer. CANCEL reads the frozen initial attempt. A completed attempt stays with the call until a later local INVITE supersedes it or the call entry is reclaimed/engine state is cleared, so duplicate final responses can be classified without reapplying state.

Exact attempt tokens guard send-failure cleanup, preventing an older failure from clearing a newer attempt. No engine-global INVITE transaction map is introduced.

## Alternatives Considered

1. **Keep the mutable `cseq` and `via_branch` fields.** Rejected because existing INFO and re-INVITE flows already prove that dialog changes corrupt transaction correlation.
2. **Add three parallel scalar fields for INVITE CSeq, branch and URI.** This gives a smaller diff but leaves purpose, offer, auth count, completion and cleanup as independently mutable fields whose invariants can drift.
3. **Use a call-owned operation and attempt value object.** Selected because it matches existing call ownership, keeps related invariants together and supports later work on ACK, timers, hold and CANCEL.
4. **Create an engine-wide generic transaction state machine.** Deferred because it duplicates current call ownership and expands this proposal into timer, retransmission and teardown work.

## Consequences

Valid INVITE responses remain matchable after unrelated dialog requests, and mixed or superseded identities cannot mutate the current operation. Incoming and outgoing transaction branches have unambiguous owners. Later work on ACK, timers, hold and CANCEL can reuse this identity boundary.

The model retains one current local attempt per call and adds in-memory strings/socket data. Call sites must allocate dialog CSeq explicitly and must use exact-attempt cleanup. The alpha also has a bounded ACK cache and [separate transaction timers](../DESKTOP_RELIABILITY.md#calls-and-audio).

## Security And Privacy

Keep Request-URI and destination private to SIP state. Exclude them from IPC, persistence and logs. Attempt identity contains no credentials or SDP. The candidate's separate retransmission state temporarily holds the exact outgoing INVITE, including SDP and any Digest response, in memory. Clear that packet when the transaction leaves Calling. Never include it in logs or reports. Duplicate responses for earlier attempts must match the original source endpoint before replaying a cached ACK.

## Compatibility And Migration

[Proposed ADR-0007](0007-tls-sdes-srtp.md) extends this UDP scope
to the exact TLS connection for TLS accounts. The attempt identity remains
call-owned on both transports.

No frontend, IPC, database, settings, keychain, filesystem or package migration is required. UDP and existing same-IP/different-port response behavior remain supported. Forked 2xx handling, proxy route-set correctness, non-2xx ACK, authentication header selection and transaction timers remain outside the scope of this ADR.

## Validation

Automated tests cover INFO between INVITE and response, exact/mixed/old keys, auth attempt replacement and frozen URI, duplicate final classification, CANCEL identity after dialog CSeq changes, incoming branch independence, exact send-failure cleanup and call-owned cleanup. Full Rust formatting, clippy and tests must pass. Independent SIP protocol review and human compatibility review are required before merge/release. Real-PBX forked responses, packet loss and timer behavior remain manual/follow-up evidence.

## Rollback

Revert the internal SIP structs, call-site migration, correlation helpers and focused tests together. No data rollback is needed. If the ownership boundary later proves insufficient, supersede this ADR rather than rewriting it after acceptance.
