# Compatibility Matrix

## Windows alpha scope

The table describes the [v0.1.1 candidate](releases/v0.1.1.md). The
[v0.1.0 packages](releases/v0.1.0.md) default to TLS + SRTP and lack
TCP and mixed mode.

| Area | Candidate behavior |
| --- | --- |
| Operating system | Windows x64 only. Exact Windows versions require packaged testing. |
| SIP transport | IPv4 over UDP (new account default), TCP, UDP + TCP, or TLS 1.2 or 1.3 (experimental) |
| SIP authentication | Digest MD5 with `qop=auth` or no `qop` |
| Incoming signaling peer | The account's open TCP or TLS flow, or the resolved registrar IP for UDP with a potentially different source port |
| Audio codecs | G.711 PCMA and PCMU |
| Outgoing early media | Plain RTP can receive audio after compatible SDP in `183`. SRTP waits for the final answer. All modes require compatible final SDP. |
| RTP source | Negotiated IP only. Port changes on that IP require RTP probation. |
| Media security | Plain RTP by default. TLS + SRTP requires SDES-SRTP (experimental). |
| DTMF | SIP INFO, including when `Auto` is selected |
| Call answer | Manual |
| Blind transfer | In-dialog REFER for connected/on-hold calls; completion requires a final successful `refer` NOTIFY and a confirmed BYE response |
| Packages | Unsigned per-user NSIS installer and Portable ZIP. Install, launch, upgrade and removal require manual checks. |

## Connection setup

Start with the [account settings](../README.md#connect-a-test-account).
Use UDP or TCP with plain RTP only on a trusted test network. TCP alone
provides no encryption. TCP and TLS require a PBX that reuses the outgoing
connection for inbound calls. Calltrix does not open a TCP listening port.

**UDP + TCP** requires both protocols at the same IPv4 address and port.
An initial REGISTER, INVITE or MESSAGE up to 1,300 bytes uses UDP. Larger
requests use TCP. A TCP registration stays on TCP. Authentication retries,
registration refreshes and dialog traffic stay on their original flow.
If the additional connection fails, the large request fails and the UDP
registration stays online. Calltrix never retries TLS over a plain transport.

Use a separate profile from v0.1.0. Saving account changes in the older
build can discard the mixed-mode setting. Follow the
[rollback instructions](releases/v0.1.1.md#upgrading-and-rolling-back).
If the account has stored messages, create a separate account to switch transports.

For TLS, enter the registrar's DNS name in the server field and use its TLS
port. Calltrix connects directly to an IPv4 address for that name. There
is no TLS service discovery through SRV records. The server must accept
incoming and outgoing calls on the same connection that Calltrix opens.

| Symptom | What to check |
| --- | --- |
| TLS certificate error | The name must match the certificate and Windows must trust its chain. An IPv4 address needs a matching IP entry in the certificate. Check expiry and the PC clock. Ask the administrator to fix the chain or deploy the approved internal CA. There is no bypass. |
| TLS connection error | Verify the server, IPv4 reachability and TLS port with the administrator. A UDP port may have a different number. After a connection closes, reconnect explicitly. |
| Online, but a secure call fails | Confirm that the PBX supports G.711 and the SDES profile below in both directions. Successful registration checks signaling only. |
| Cannot save a change | Re-enter a stored password when changing connection security. Changing the server, port, SIP transport or SIP identity of an account with messages requires a separate account. |
| Cannot switch accounts after a TCP or TLS disconnect | Reconnect the same account or wait for the previous registration to expire. A dropped connection does not confirm that the PBX removed the old contact. |

The **TLS + SRTP** profile requires one audio stream with `RTP/SAVP`
and SDES `AES_CM_128_HMAC_SHA1_80`. The PBX must support an inline key
without a lifetime, master key identifier or extra session parameters.
Hold and resume must retain the negotiated crypto tag and keys.
Calltrix will fail a call that requires SRTP if it cannot negotiate it.
Choosing **TLS only** explicitly selects plain `RTP/AVP` audio.
When you answer over TCP or TLS, Calltrix waits for the PBX to acknowledge
the answer before enabling audio. A missing ACK can cause silence followed
by a timeout. Check that the PBX sends the ACK over the registered connection.

## Explicitly Unsupported In The Alpha

- macOS and Linux release artifacts
- `sips:` addresses, client TLS certificates and separate inbound TCP or TLS connections
- optional SRTP, SRTP over plain UDP or TCP signaling, DTLS-SRTP, mid-call rekeying,
  ICE and STUN
- outbound SIP proxy routing
- providers that originate inbound requests from an unconfigured SBC address
- dialog authentication challenges that require sending credentials to
  a different endpoint from the original registration
- media relays that send from a different IP than advertised in SDP
- blind-transfer dialogs whose selected Contact/Route next hop is not the
  established IPv4 signaling peer (including hostname-only or alternate-port
  route sets)
- unattended automatic answer
- automatic call forwarding and SIP presence publishing
- local call recording, including automatic recording from legacy preferences
- attended transfer
- RFC 2833 or in-band DTMF selection
- video capture, transport, decode, or render
- conference audio mixing

Unsupported account values may remain in legacy persisted data, but the Rust
runtime rejects them without silently downgrading to UDP/plain RTP.

The UDP registrar-IP check and plain TCP provide no cryptographic authentication. Plain SIP,
authentication challenges, signaling metadata, MESSAGE bodies, SIP INFO digits,
and plain RTP can be observed or spoofed on an untrusted network. Do not use the
alpha for sensitive communications or PIN entry. Use a trusted test network.
Even with TLS and SRTP, the PBX can access the media keys. See the
[traffic privacy limits](SECURITY_MODEL.md#traffic-when-you-use-a-sip-account).

## Planned Expansion

macOS and Linux follow only after the Windows alpha has repeatable installer,
provider, device, network interruption, recovery, and soak evidence. Each new
transport, media-security mode, signaling-peer policy, and OS target requires
runtime implementation, automated tests, specialist review, and updated manual
matrix rows.

## Build toolchain

Use Node.js 24 and stable Rust for Windows x64. The crate declares Rust 1.90
as its minimum. To check that minimum independently, install the 1.90.0
MSVC toolchain and run this command from `src-tauri/`.

```text
cargo +1.90.0 check --all-targets --all-features --locked
```

Record the exact toolchain and result for each release. A build check alone
cannot establish packaged runtime or provider compatibility.

## Manual Evidence Required Per Release

Test both packages independently in clean Windows test environments. Start
with [package verification](releases/v0.1.1.md#choose-and-verify-one-package).
Record the package SHA-256, source revision, Windows build, CPU architecture,
WebView2 version and date. For each scenario, record the expected and observed
behavior and a result of **Passed**, **Failed** or **Not tested**. Record a
reason for any skipped scenario. Repeat affected checks after rebuilding.

Use synthetic accounts. Keep detailed topology, provider and recovery
evidence private. Remove account data, network addresses, recordings and
diagnostic exports from public summaries. A CI runner result alone cannot
confirm a packaged Windows scenario.

### Scenarios

- Windows version and CPU architecture
- installer install/uninstall/upgrade result
- [Portable validation](RELEASE_PROCESS.md#local-windows-portable-package),
  including restart, transfer, profile isolation and unwritable storage
- provider or PBX and authentication mode
- registrar and inbound signaling address topology
- registration and reconnect result
- two accounts with the same extension on different PBXs. Check thread
  separation, unread counts and deletion. Switch accounts with a draft open,
  retry after a timeout and verify the original recipient and account.
  No message should be sent automatically on startup or account change.
  Incoming MESSAGE requires the same SIP domain and a user that needs no
  dial-string normalization. Check a foreign domain and a punctuated user
  with the same digits. Both should receive 403 without writing a message.
  Check password rotation and the block on changing a stored conversation's
  SIP identity in place.
- [connection security checks](#connection-security-on-windows), keyboard
  access and readability at 320 × 600
- inbound/outbound two-way audio
- local recording remains unavailable with saved auto-recording preferences
  and no new recording file appears after a test call
- DTMF, hold/resume, incoming redirect, blind transfer, and hangup
- blind-transfer rejection, failed final NOTIFY, and missing-NOTIFY timeout retain the original call
- built-in, USB, and Bluetooth audio-device results
- known failures and unverified scenarios
- [controlled signaling loss and media checks](#controlled-signaling-loss-and-media)
- [account recovery checks](#account-recovery-on-windows)
- packaged Unix `0600` verification for private files, documented separately
  from the Windows results. This check does not extend the Windows alpha
- credential upgrade/downgrade bridge or explicit password re-entry, subject to
  approval of proposed ADR-0004
- packaged Windows normal and minimized double-launch behavior for the
  single-instance lifecycle

### Connection security on Windows

Real PBX interoperability for these profiles is **Not tested** in this
candidate. Use synthetic accounts and a controlled PBX. Record the profile,
PBX version, TLS version and negotiated media suite. Keep keys, SDP, SIP
traffic, identifying details and recordings out of the report.

- Create an account and check that UDP + RTP on port 5060 is selected.
  Verify the suggested port for each mode and retain a custom port when
  changing modes. Reopen existing UDP and TLS accounts without changes.
  Confirm a security change requires re-entry of a stored password.
- On a disposable profile, check the [v0.1.0 rollback precautions](releases/v0.1.1.md#upgrading-and-rolling-back)
  with and without stored messages. Confirm a mixed account cannot silently
  reuse its password after an older build removes the mixed-mode setting.
- Test incoming calls on the dialer and other tabs with the main window
  minimized, maximized and restored, including mixed-DPI displays.
  Check for one separate window with no duplicated actions, a long caller
  name, keyboard focus preferences, a second call and the recovery card
  after a window failure.
- With a disposable profile, repeat three incoming calls at compact size.
  Let each ring for 20 seconds, resize the main window and open and cancel
  Transfer. Verify that the same card stays above ordinary windows until
  an action completes or the caller hangs up. Repeat with a recovery
  notice expanded. During a final test call, close the main window and
  check that the process and all call windows exit. Reopen that profile
  and check for an unexpected incomplete-session warning.
- With UDP + TCP, check a small request and a MESSAGE over 1,300 bytes
  on a dual-transport registrar. Interrupt the auxiliary stream and verify
  that UDP stays registered. Check that a TCP-only account cannot fall
  back to UDP on refusal.
- Go online and then offline twice. Have the registrar return a matching
  `200 OK` that lists this device's `Contact` with a positive lifetime,
  then repeat with the lifetime omitted. Verify immediate **Offline** in
  both cases, no follow-up query and continued registration of a second
  device. Check that a stale response cannot confirm disconnection and
  that rejection or timeout offers **Retry**.
- Register using a trusted certificate, refresh, send a test MESSAGE and
  unregister. Try an untrusted certificate and a wrong server name.
  Confirm registration fails before SIP authentication and no UDP retry
  occurs. Interrupt TLS while online and during a call. Check cleanup
  and a fresh connection after explicit reconnect.
- For each profile, make and receive calls, check both audio directions,
  DTMF, hold, resume and hangup. Compare both the call view and compact
  bar with the [expected labels](../README.md#connect-a-test-account).
  Confirm the negotiated profile independently on the test PBX.
- In required SRTP mode, verify that no remote audio plays and no
  microphone audio leaves before answer. Local ringback can still play.
  Check rejection of plain RTP offers and answers. Verify that an incompatible re-INVITE never
  opens an unencrypted stream. Repeat with a PBX offering only DTLS-SRTP.
  Confirm that unauthenticated or replayed media cannot play.

### Controlled signaling loss and media

Use a lab PBX and test accounts. Keep raw traffic private.

- On UDP, drop the first outgoing INVITE and check the retry. Withhold all
  responses and check the 32-second timeout. Return `180` and verify no
  further retries and a 64-second total setup limit. Repeat with `401`
  and `407` to check that only the current attempt retries.
- On TLS, delay responses to REGISTER and INVITE beyond the first UDP
  retry interval. Check for a single request per attempt and verify
  timeouts without responses. Withhold ACK for a successful incoming
  answer and verify the PBX still receives the repeated `200 OK`.
- Switch registrations while audio opens and confirm the old call cannot
  send its initial INVITE under the replacement registration. Confirm
  that late challenges cannot use the replacement account's credentials.
- Drop an outgoing ACK. Repeat the earlier `401`, `407` or `200` during
  the next INVITE transaction. Check that only the ACK repeats.
- Drop the first `200 OK` for an incoming INVITE and re-INVITE. Verify
  retransmission, then send ACK and verify retries stop. Withhold ACK for
  32 seconds and check BYE, media shutdown and one history row. Repeat
  with a local hangup before ACK and with a crossing remote BYE.
- Send an overlapping re-INVITE and repeat it after ACK. Check that the
  cached `491` leaves the accepted media unchanged. On UDP, drop a decline or
  `487` and check for a retry without BYE or duplicate history.
- Verify no outgoing call RTP before SDP. For plain RTP, check reception
  without transmission after a compatible `183`, silence during an authentication
  retry and two-way audio after a compatible `sendrecv` final answer.
- Confirm that RTP from an unnegotiated IP cannot redirect audio. Check
  port changes on the negotiated IP and a new address negotiated by SDP.
- Cancel while answering, delay device startup beyond ten seconds and
  disconnect a USB device. Check response to hangup, meter and loopback
  shutdown, recovery and another call after device release.

### Account recovery on Windows

- Interrupt a test upgrade containing multiple legacy passwords. Verify
  that all values are recoverable from the vault before the sanitized
  rewrite, or that the original remains and account writes are locked.
  Repeat with a missing vault and an unverified `v1:` value.
- Test restart after each file or vault failure. A missing account file
  cannot confirm removal. Check that duplicate journal fields, incomplete
  reads and corrupt accounts never cause credential cleanup.
- Check recovery notices, preserved originals and blocked registration
  with an unavailable password. Enumerate Windows DACL entries on account,
  journal, temporary and recovery files and their recovery directories.
  Record permission results without filenames, identifiers or secrets.
