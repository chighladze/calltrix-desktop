# Changelog

All notable changes to this project will be documented in this file.

The format is based on Keep a Changelog and this project follows Semantic Versioning.

## [Unreleased]

### Changed
- SIP connection warnings appear only in account settings. The title bar
  shows registration status. Connected and held calls show the protocols
  in use, such as **UDP + RTP** or **TLS + SRTP**.
- Calltrix now shows **Offline** as soon as the SIP server replies `200 OK`
  to the disconnection request, even if the reply still lists this device.
  Calltrix no longer sends a second request to check the contact list.

## [0.1.1] — Windows x64 public alpha

See the [v0.1.1 release notes](docs/releases/v0.1.1.md) for package
verification and rollback precautions.

- New accounts start with UDP and plain RTP on port 5060. Existing accounts
  keep their settings. TCP and size-based UDP + TCP join the two TLS options.
  Only TLS + SRTP protects both signaling and audio to the provider.
- Incoming calls use a new ringtone and a separate window that stays above
  other apps while ringing. The dialer no longer duplicates incoming actions. A recovery
  card keeps the controls accessible if the separate window cannot open.
- The title bar shows a compact security indicator with details on hover
  and keyboard focus.
- The dialer places the number field directly below the account selector.
  Hover over **Call** to see why a call is unavailable.
- The title bar shows **Retry** when the SIP server has not confirmed
  disconnection. Removal requests include a zero lifetime for the contact.
  Changing accounts during a status change no longer sends duplicate removals.
- Changing transport or media security while composing a message blocks
  sending the old draft. Verify the number and start a new message.
- Keep profiles separate. Saving account changes in v0.1.0 can remove the
  UDP + TCP setting. Select it again in v0.1.1 and re-enter the password
  when prompted. If the account has stored messages, create a separate
  account to switch transports.

## [0.1.0] — Windows x64 public alpha

The [v0.1.0 release notes](docs/releases/v0.1.0.md) cover the unsigned
installer and Portable ZIP. Use a fresh test profile. Upgrading a production
profile is unsupported.

### Dependencies
- Updated notification dependencies and moved Linux D-Bus integration to
  zbus 6.9.0. The Windows single-instance implementation remains unchanged.

### Added
- Experimental SIP over TLS and SDES-SRTP for G.711 audio. New accounts
  default to **TLS + SRTP** on port 5061. **TLS only** leaves audio
  unencrypted. **UDP + RTP** keeps the original compatibility mode.
  Existing accounts retain their settings.
- Connection details before registration and a runtime security label
  in the active call view and compact call bar.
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
- Outgoing UDP INVITEs retry until a matching response or timeout. Successful
  answers on both transports and tracked UDP declines retry until acknowledged or timed out.
  A missing ACK for a successful answer can end the dialog after 32 seconds.
- Initial audio setup has a ten-second timeout. Device shutdown runs outside
  the SIP loop. New attempts can return busy while drivers are still closing.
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
- Manual incoming-call Answer commits established state only after the
  transport accepts the complete 200 OK. TLS queues the response for writing.
- Outgoing-call prefixing is limited to numeric destinations longer than three
  digits and avoids adding a prefix already present at the start. Transfer and
  SIP MESSAGE targets are unchanged.
- SIP keep-alive cadence is configured independently per account; `0` disables
  it, while nonzero values are bounded and apply only after registration.
- Successful edits disconnect an existing registration snapshot and require an
  explicit reconnect. Disabled accounts cannot start registration.
- Account persistence stages file/keychain changes before publishing them to
  runtime readers, writes `accounts.json` through a synced same-directory
  temporary file and atomic replacement, and rolls back credential changes
  after ordinary write failures.
- The public account fields remain unchanged. Active calls and call-state
  events gain an optional `mediaSecurity` field. The internal on-disk
  account DTO gains an optional `credentialRef` for the versioned keychain-slot
  design governed by proposed ADR-0004.
- Outgoing calls require the selected account to match the exact successfully
  registered configuration, preventing edited settings from being used before
  an explicit reconnect.
- Development builds use Node.js 24 and declare Rust 1.90 as the minimum.
- Both Windows packages include the MIT license and third-party notices.
- The incoming, ringback, busy, connect and disconnect sounds use synthesized tones.

### Security
- TLS verifies the configured server against platform trust. Required
  SRTP waits for the final answer and authenticates incoming packets
  with replay protection. No automatic downgrade is permitted. The PBX
  can access media keys. Provider interoperability remains unverified.
- Separate message threads by SIP account and recipient. Sending requires a
  current registration. Retrying a failed message keeps the original account,
  recipient, text and delivery ID.
- Updated the Tauri runtime and JavaScript API to 2.12.5, refreshed the
  locked Tao and npm semver dependencies, and removed obsolete Windows
  audit allowances for five unic crates.
- Outgoing calls recheck the original registration after audio startup.
  INVITE and transfer challenges cannot use a replacement registration.
  Initial early media is receive-only and RTP source changes are restricted
  to ports on the negotiated IP.
- An unavailable password blocks registration. Credential cleanup checks
  the committed account state and rejects ambiguous recovery journals.
- SIP/account/message/transfer inputs are validated before they reach signaling code.
- Changing a registrar, connection security or authentication identity requires re-entering an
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
- A legacy account file is rewritten without passwords only after all disk
  passwords have been verified against the vault. Corrupt originals and old
  account backups move into [private recovery folders](docs/SECURITY_MODEL.md#account-recovery)
  and may still contain passwords. Migration, downgrade, retention and vault
  cleanup need maintainer approval under proposed ADR-0004.

## Initial development baseline — 2026-02-27

This date records the first development baseline using version `0.1.0`.

### Added
- Initial Calltrix desktop SIP softphone baseline.
