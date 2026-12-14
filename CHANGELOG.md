# Changelog

All notable changes to this project will be documented in this file.

The format is based on Keep a Changelog and this project follows Semantic Versioning.

## [Unreleased]

The [v0.1.0 release notes](docs/releases/v0.1.0.md) describe the unsigned
Windows x64 alpha candidate. Publication and upgrade approval are pending.

### Added
- Windows packaging checks for the NSIS installer and Portable ZIP, with
  SHA-256 checksums and a versioned download manifest.
- A local Windows x64 Portable build that keeps settings, contacts, history,
  messages and notes in a separate `data/` folder next to the executable.
  SIP passwords remain in the Windows credential vault.
- Open **My Day** beside History to review local SIP sessions, calls and
  reminders for today, yesterday or the last 7 or 30 days. Filter by account,
  expand hourly counts and compare call results with the preceding period.
- Callback-confirmed audio device recovery and switching, shared audio meters,
  local audio issue codes, and integer-PCM microphone testing.
- Call-popup readiness and terminal cleanup, native monitor-aware placement,
  a renderer error boundary, and bounded local launch observations.
- A compact notification center with incident-aware dismissal and accessible
  details for recovery, incoming-call actions and Notes window errors.
- Durable pending call history with idempotent replay, declined-call history,
  guarded history refresh/search, and row-level contact import feedback.
- Explicit isolated development profiles and source/release candidate checks.
- Local operator notes with optional reminders, startup catch-up, completion
  tracking, active-call and call-history context, and a dedicated pinnable
  Notes window.
- OSS readiness baseline docs and workflows.
- Modular Rust command, settings, SIP, RTP, and validation layers.
- Database/settings corruption recovery notices, atomic settings patches, and shared TypeScript/Rust contract fixtures.
- Call-quality diagnostics, microphone guidance/reset, persistent microphone and speaker mute preferences, and resilient media recovery.
- Theme presets, configurable incoming-call answer hotkey, editable history redial, copy-number action, and manual incoming-call redirect.
- Compact-window dialer and account workflows, including bounded animated dial
  input, keyboard call submission, hold-to-delete, account status cards, direct
  account creation, and standard title-bar maximize/restore behavior.
- Shared, accessible incoming-call action progress across the main and popup
  windows, with duplicate incoming-event suppression.
- Optional per-account dialing prefixes for ordinary outgoing calls. The
  configured prefix is stored with the SIP account and is not a provider or
  application-wide policy.
- A compact, accessible SIP account editor for supported registrar, identity,
  authentication, dialing, and registration settings.
- Desktop single-instance handling through the official Tauri v2 plugin. A
  normal secondary launch makes a best-effort request to show, unminimize, and
  focus the existing main window. Automatic updates remain excluded.
- CI boundary checks for raw Tauri IPC, inline SQL, sensitive logging, Linux Tauri dependencies, and release readiness.

### Changed
- Source snapshots require a clean working tree unless `--allow-dirty` is
  explicitly selected.
- Dialer now shows account readiness and a labeled Call action, groups Redial,
  Contact, Audio and DND, and uses keyboard-contained account/audio dialogs;
  compact speaker and microphone volume sliders flank Call; active-call End and
  blind-transfer progress are clearer.
- Hold/resume completes on its SIP outcome. UDP termination retries and exact
  response correlation cover loss and cancellation crossing a successful INVITE.
- Existing dialogs remain eligible for valid remote termination after Offline;
  new requests still require a trusted registered account. Incoming requests
  may target the registered Contact while preserving a DID in `To`.
- Registration distinguishes pending and failed unregister from confirmed
  Offline. Local ringback hands off only after accepted remote RTP.
- Dial input is cleared on call termination only when it still belongs to that
  outgoing attempt; edits made while the call is active are preserved.
- SIP registration, dialog, transfer, SDP, media, and transport code is split into focused modules.
- RTP jitter, resampling, packet validation, source probation, playout recovery, and G.711 correctness are hardened.
- Settings writes now serialize and merge patches to prevent unrelated UI changes from overwriting each other.
- Application shutdown gracefully ends active calls and unregisters enabled accounts.
- SIP registration now bounds and verifies the initial UDP send, preserves
  401/407 authentication header semantics, and isolates concurrent or stale
  registration transactions. UDP REGISTER client transactions retransmit with
  Timer E backoff capped at T2 and terminate with Timer F cleanup scoped to the
  exact transaction.
- Manual incoming-call Answer commits established state only after a complete
  200 OK send and restores retryable state when the send fails.
- Outgoing-call prefixing is limited to numeric destinations longer than three
  digits and avoids adding a prefix already present at the start. Transfer and
  SIP MESSAGE targets are unchanged.
- UDP keep-alive cadence is configured independently per account; `0` disables
  it, while nonzero values are bounded and apply only after registration.
- Successful edits disconnect an existing registration snapshot and require an
  explicit reconnect. Disabled accounts cannot start registration.
- Account persistence stages file/keychain changes before publishing them to
  runtime readers, writes `accounts.json` through a synced same-directory
  temporary file and atomic replacement, and rolls back credential changes
  after ordinary write failures.
- The public Account/IPC contract remains unchanged. The internal on-disk
  account DTO gains an optional `credentialRef` for the versioned keychain-slot
  design governed by proposed ADR-0004.
- Outgoing calls require the selected account to match the exact successfully
  registered configuration, preventing edited settings from being used before
  an explicit reconnect.
- Development builds use Node.js 24 and declare Rust 1.89 as the minimum.
- Both Windows packages include the MIT license and third-party notices.
- The incoming, ringback, busy, connect and disconnect sounds use synthesized tones.

### Security
- SIP/account/message/transfer inputs are validated before they reach signaling code.
- Changing a registrar or authentication identity requires re-entering an
  existing password. If OS credential availability cannot be established, the
  change fails closed instead of rebinding an unknown stored secret.
- Account identifiers are centrally bounded and restricted to control-safe
  ASCII characters at account, registration, call, and messaging IPC entry
  points.
- Keychain recovery records contain only allowlisted event fields, are capped
  at 64 KiB with one rotated backup, and prune legacy records that contain raw
  errors or account identifiers.
- Diagnostics export sanitizes sensitive values and omits credentials, subscriber numbers, SIP URIs, and raw SDP.

### Upgrade and downgrade notes

- After an account reference is atomically committed and its legacy keychain
  slot is cleaned up, a direct downgrade cannot load that password. Downgrade
  requires an approved migration bridge or explicit password re-entry.
- Legacy raw corrupt-account backups are intentionally purged because they may
  contain plaintext credentials or SIP identity data. Deletion is irreversible.
  The migration, downgrade, and destructive deletion policy remains governed by
  proposed ADR-0004 and requires explicit maintainer approval before release.

## Initial development baseline — 2026-02-27

This date records the first development baseline using version `0.1.0`.
The public alpha release date is still open.

### Added
- Initial Calltrix desktop SIP softphone baseline.
