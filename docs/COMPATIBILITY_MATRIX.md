# Compatibility Matrix

## Windows alpha scope

| Area | Candidate behavior |
| --- | --- |
| Operating system | Windows x64 only. Exact Windows versions require packaged testing. |
| SIP transport | IPv4 UDP to the configured registrar |
| Incoming signaling peer | Resolved registrar IP with a potentially different source port |
| Audio codecs | G.711 PCMA and PCMU |
| Media security | Unencrypted RTP only |
| DTMF | SIP INFO, including when `Auto` is selected |
| Call answer | Manual |
| Blind transfer | In-dialog REFER for connected/on-hold calls; completion requires a final successful `refer` NOTIFY and a confirmed BYE response |
| Packages | Unsigned per-user NSIS installer and Portable ZIP. Install, launch, upgrade and removal require manual checks. |

## Explicitly Unsupported In The Alpha

- macOS and Linux release artifacts
- TCP or TLS SIP signaling
- SRTP, ICE, and STUN
- outbound SIP proxy routing
- providers that originate inbound requests from an unconfigured SBC address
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

The alpha's registrar-IP check is not cryptographic authentication. UDP SIP,
authentication challenges, signaling metadata, MESSAGE bodies, SIP INFO digits,
and plain RTP can be observed or spoofed on an untrusted network. Do not use the
alpha for sensitive communications or PIN entry. Use a trusted test network.

## Planned Expansion

macOS and Linux follow only after the Windows alpha has repeatable installer,
provider, device, network interruption, recovery, and soak evidence. Each new
transport, media-security mode, signaling-peer policy, and OS target requires
runtime implementation, automated tests, specialist review, and updated manual
matrix rows.

## Build toolchain

Use Node.js 24 and stable Rust for Windows x64. The crate declares Rust 1.89
as its minimum. To check that minimum independently, install the 1.89.0
MSVC toolchain and run this command from `src-tauri/`.

```text
cargo +1.89.0 check --all-targets --all-features --locked
```

Record the exact toolchain and result for each release. A build check alone
cannot establish packaged runtime or provider compatibility.

## Manual Evidence Required Per Release

Test both packages independently in clean Windows test environments. Start
with [package verification](releases/v0.1.0.md#choose-and-verify-one-package).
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
- inbound/outbound two-way audio
- local recording remains unavailable with saved auto-recording preferences
  and no new recording file appears after a test call
- DTMF, hold/resume, incoming redirect, blind transfer, and hangup
- blind-transfer rejection, failed final NOTIFY, and missing-NOTIFY timeout retain the original call
- built-in, USB, and Bluetooth audio-device results
- known failures and unverified scenarios
- real-PBX authentication and behavior during controlled network loss,
  retransmission, and ACK-timeout scenarios
- packaged Windows account persistence under controlled power-loss and
  credential-store fault injection
- packaged Windows DACL ACE enumeration for private account, journal,
  quarantine, and temporary files
- packaged Unix `0600` verification for private files, documented separately
  from the Windows results. This check does not extend the Windows alpha
- credential upgrade/downgrade bridge or explicit password re-entry, subject to
  approval of proposed ADR-0004
- packaged Windows normal and minimized double-launch behavior for the
  single-instance lifecycle
