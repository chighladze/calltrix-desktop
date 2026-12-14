# Calltrix Architecture

## Overview
Calltrix is a desktop SIP softphone built with:
- Frontend: React + TypeScript + Zustand
- Desktop runtime: Tauri v2
- Backend: Rust (SIP signaling, RTP/media, persistence)

The `0.1` release boundary is Windows-first. Its supported network/media path is
IPv4 UDP SIP with plain G.711 RTP audio. Persisted model fields for future
TCP/TLS, SRTP, ICE, proxy, video, conference, and additional OS support remain
backward-compatible, but Rust capability guards fail closed before side effects.
See [ADR-0001](adr/0001-windows-first-alpha-capabilities.md).

## Runtime boundaries
- `src/` contains UI, navigation, state stores, and typed API wrappers.
- `src-tauri/src/lib.rs` owns application lifecycle, event bridging, recovery notices, and graceful SIP shutdown.
- `src-tauri/src/commands/` is the validated Tauri IPC boundary grouped by domain.
- `src-tauri/src/sip/` contains focused modules for registration, transport, parsing, transactions, dialogs, call control, transfer, SDP, media controls, and messaging.
- `src-tauri/src/rtp/` contains media transport and session handling.
- `src-tauri/src/rtp/audio_quality.rs` owns bounded voice conditioning and playout smoothing.
- `src-tauri/src/db.rs` owns all SQL, migrations, and corruption recovery.
- `src-tauri/src/settings.rs` coordinates atomic settings access; `src-tauri/src/settings/` separates accounts, keychain, normalization, and persistence.

## Data flow
1. UI triggers typed function in `src/utils/api.ts`.
2. API wrapper calls Tauri `invoke(...)` command.
3. A domain command validates input and delegates to SIP/DB/settings services.
4. Rust emits events back to UI for call state and notifications.

## Reliability constraints
- Real-time audio requires optimized dev profile in Rust.
- Desktop startup registers the official single-instance plugin first; normal
  secondary launches request a best-effort restore and focus of the existing
  main window without replacing SIP, media, or domain safety controls. See
  [ADR-0003](adr/0003-single-instance-desktop-lifecycle.md).
- Account lifecycle commands serialize changes. Before registering another
  account, the backend waits for a correlated successful unregister response
  from the previous account's registrar.
- Settings patches are merged, normalized, persisted, and published while holding one write lock.
- Account-list writes clear passwords from JSON, sync a same-directory temporary
  file, atomically replace `accounts.json`, and publish the new in-memory list
  only after persistence succeeds.
- RTP callbacks avoid blocking work. Packet reordering, PLC and resampling
  run outside device callbacks. The Windows alpha blocks local call recording.
- SIP and RTP modules are performance-sensitive and require focused testing.
- Settings/account storage must avoid exposing sensitive values in logs.
- UDP REGISTER client transactions use Timer E retransmission from T1 to the T2
  cap and Timer F termination. Final responses cancel only the correlated
  account/Call-ID/branch/CSeq transaction; timeout cleanup cannot remove a
  replacement transaction.

## SIP account configuration

- The account editor exposes only the supported Windows-alpha path: account
  label, registrar host and port, SIP username/domain, authentication username,
  password, display name, dialing prefix, REGISTER refresh, UDP keep-alive, and
  registration eligibility. Future proxy, TCP/TLS, SRTP, ICE/STUN, presence,
  dial-plan, caller-privacy, address-rewrite, voicemail/MWI, and session-timer
  fields remain fail-closed and are not presented as working controls.
- Dialing prefix, registration refresh, and keep-alive are stored independently
  on every account. Keep-alive `0` disables CRLF traffic; other accepted values
  are sent only for a registered, non-unregistering account context.
- `enabled` means the account is eligible for registration. It does not promise
  automatic startup registration. A disabled account is rejected before SIP
  runtime startup.
- A registration context owns a snapshot of account network and authentication
  data. Every successful account edit disconnects that snapshot; the user must
  explicitly reconnect before the new values are used. Outgoing-call setup also
  verifies that the current account exactly matches a successfully registered,
  non-unregistering snapshot before allocating call or media resources.
- A blank password preserves the keychain secret only for non-identity edits.
  Changing registrar host/port, SIP username/domain, or authentication username
  requires explicit password re-entry when a secret is already stored. The
  runtime tracks credential availability as absent, present, or unavailable;
  an identity-changing edit fails closed when keychain state cannot be resolved.

## Outgoing call coordination

Dialer, contacts and history use the shared frontend outgoing-call coordinator.
It owns one unresolved local attempt in the call store across route changes and
requires an explicitly registered account. A local attempt never supplies a
synthetic call ID to backend controls: pre-result events are buffered by their
real ID and bound only when the command returns that same ID. Terminal evidence
prevents a late command response from restoring an ended call.

Cancellation before the command returns records intent. The 15-second UI
watchdog exposes an unconfirmed result and retains the duplicate-call guard
until the backend command settles; it does not cancel Rust media preparation.
A hangup is requested for a late live call; failure remains visible and can be
retried. Exact-ID recovery for an overflowing event buffer is bounded to that attempt; general snapshot freshness and recovery
remain separate work. See the [dialer workflow](DIALER_WORKFLOW.md).

## Security boundaries
- Tauri capabilities must follow least privilege.
- Sensitive values, phone numbers, SIP URIs, authentication headers, and raw SDP must never be logged.
- Windows stores SIP passwords in the credential vault. Installed builds retain
  their service identity. Each [Portable profile](adr/0006-windows-portable-profile.md)
  has its own credential namespace.
- Keychain recovery records use allowlisted event fields without account IDs or
  backend errors. The active file is bounded to 64 KiB, has one rotated backup,
  and unsafe legacy records are removed during startup preparation.
- Account identifiers accepted over IPC are limited to 128 ASCII letters,
  digits, hyphens, or underscores before account, registration, call, or
  messaging operations are delegated to runtime services.
- Shell access should remain minimal and explicitly justified.
- Incoming alpha SIP requests must match an active registered AOR and the
  resolved registrar source IP, or target that registration's Contact. Existing
  dialog termination retains exact peer/dialog checks after unregister. Separate
  inbound SBCs require a future explicit trust configuration.

## Desktop reliability boundaries

[Desktop reliability](DESKTOP_RELIABILITY.md) describes bounded hold/termination,
audio replacement, call-window readiness, durable history and explicit development
profiles. `call_history.rs` owns bounded asynchronous writes while `db.rs` owns
migration 3, durable staging and replay. `runtime_diagnostics.rs` owns local launch
markers and a payload-free panic observation. No remote collection is introduced.
Migration 4 adds a nullable report to both the pending and committed history
row. A terminal SIP notification captures its final media and signaling evidence
before releasing the session. The history worker stages the report with the
same history ID. Main-window commands retrieve one stored report or export
its technical counters and locally generated identifiers to the diagnostics directory.
New placement commands are main-window-only and do not expose native monitor
enumeration permissions to renderers. Device names remain local IPC data.

## My Day

`MyDayTracker` in `src-tauri/src/my_day.rs` samples the confirmed registration
when the SIP event bridge receives a registration change. A 30-second worker
also checks for missed transitions and checkpoints the active interval.
Only one account can be registered. A transition invalidates the main window's
summary via the payload-free `my-day-changed` event. The worker takes a
snapshot of its bounded queue before accessing SQLite. Shutdown closes the
last interval after history staging. Answer times and sources come from the
same durable call reports used by History.

Migration 5 adds `my_day_sessions` and an end-time index. Each row holds a
random interval ID, a SIP account ID and two UTC millisecond timestamps.
On restart the last stored end is final. A new process starts offline.
Older builds can leave this additive table in place. They do not record new
intervals or prune existing ones.

The main window alone has permission to call `get_my_day`. The request
accepts a fixed range and an optional validated account ID. Rust computes
system-local calendar boundaries and serializes summary reads. The database
reads bounded history batches and releases the shared connection before
parsing reports. The renderer receives session times and aggregates. See
[My Day](MY_DAY.md) for metric definitions, data scope and retention.

## Proposed credential persistence decision

[ADR-0004](adr/0004-versioned-keychain-credential-references.md) proposes
immutable versioned keychain slots, an internal persisted credential reference,
`accounts.json` as the sole commit point, and a cleanup-only recovery journal.
Its status is **Proposed**: it does not change the accepted architecture or
authorize migration, downgrade handling, or deletion of raw corrupt backups.
Working-tree implementation must not be treated as accepted or release-ready
until maintainers approve the ADR and its destructive-data policy and the
required validation evidence is recorded.
