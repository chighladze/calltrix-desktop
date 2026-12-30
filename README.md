# Calltrix

Calltrix is a free, [MIT-licensed](LICENSE) desktop SIP softphone built with
Tauri, Rust, React and TypeScript. It connects to your existing SIP account
for voice calls and messages.

**Windows x64 public alpha.** Read the [v0.1.1 release notes](docs/releases/v0.1.1.md)
before testing. New accounts default to **unencrypted UDP + RTP on port 5060**.
TLS and SRTP are experimental. Use a fresh profile and a
test account on a trusted test network. Avoid sensitive calls, messages
and PINs in this alpha.

<p align="center">
  <a href="docs/screenshots/dialer.png"><img src="docs/screenshots/dialer.png" width="30%" alt="Dialer ready to call extension 201"></a>
  &nbsp;
  <a href="docs/screenshots/active-call.png"><img src="docs/screenshots/active-call.png" width="30%" alt="Active call with hold, keypad and transfer controls"></a>
  &nbsp;
  <a href="docs/screenshots/my-day.png"><img src="docs/screenshots/my-day.png" width="30%" alt="My Day report showing time online, call counts and talk time"></a>
  <br>
  <em>Calltrix with sample data</em>
</p>

## Choose a Windows package

Use the **v0.1.1** pre-release on [GitHub Releases](https://github.com/chighladze/calltrix-desktop/releases)
when available. If the release or its checksums are missing, wait for the
verified packages. For v0.1.0, follow the [original instructions](docs/releases/v0.1.0.md).

| Package | How to use it | Where data lives |
| --- | --- | --- |
| `Calltrix-0.1.1-x64-Setup.exe` | Run the NSIS installer for your Windows user. | Your Windows user profile |
| `Calltrix-0.1.1-x64-Portable.zip` | Extract the entire folder to a private, writable local NTFS drive and run `Calltrix.exe`. | A separate `data/` folder beside the executable |

Both editions use Microsoft Edge WebView2. The installer can download the
runtime if missing. Portable requires it to be present. Before running either
package, [check its SHA-256 digest](docs/releases/v0.1.1.md#choose-and-verify-one-package).

### Calltrix Portable

The first launch creates a fresh profile with its own settings, account
details, contacts, call history, messages, notes and WebView data. The folder
is unencrypted. Protect it and any backups. Windows stores SIP passwords
separately in your credential vault. Close Calltrix before moving the folder.
Older profiles and private recovery folders can still contain passwords.
Review the [account recovery precautions](docs/SECURITY_MODEL.md#account-recovery)
before moving or backing up an existing profile.
Keep `data/portable.id` with the profile. On a different Windows account or
computer you may need to enter the passwords again. See the
[transfer and update instructions](scripts/portable-readme.txt) for NTFS
permissions and how to keep your profile when upgrading.

### Code signing policy

Unsigned packages are planned for v0.1.1. Windows may warn you when
you run them. Signing and publication each need separate
maintainer approval. The [SignPath integration](docs/SIGNPATH.md) is disabled.
See the [release process](docs/RELEASE_PROCESS.md) and the
[privacy policy](docs/SECURITY_MODEL.md#privacy-policy).

## Connect a test account

1. In Settings, choose **Add SIP account**. Enter the server name your
   phone system administrator gave you and the test account credentials.
2. Under **Registrar → SIP transport and security**, choose **TLS + SRTP** if the
   server supports SDES-SRTP. Use the suggested port unless your administrator
   specifies another one. Save, select the account and go online.
3. Place a test call. **Online** confirms registration. Check the label on
   the connected call to see how the audio is protected.

If the status changes to **Retry** while going offline, your account settings
are still saved. The server has not confirmed disconnection. Hover over the
button or focus it with the keyboard for details. Select **Retry** to request
disconnection again. Wait for **Offline** before switching accounts.

| Setting | Suggested port | Connected call label | Protection |
| --- | --- | --- | --- |
| UDP + RTP (new account default in v0.1.1) | 5060 | Unencrypted | Signaling, messages and audio sent in the clear |
| TCP + RTP | 5060 | Unencrypted | Same exposure over a TCP signaling connection |
| UDP + TCP | 5060 | Unencrypted | Selects signaling transport by request size. Audio uses plain RTP |
| TLS only | 5061 | Audio unencrypted | SIP and messages encrypted to the server |
| TLS + SRTP (recommended) | 5061 | TLS + SRTP | SIP, messages and audio encrypted to your provider |

The [published v0.1.0 packages](docs/releases/v0.1.0.md) still default to
TLS + SRTP and do not include TCP or mixed mode. Keep test profiles separate.
Review the [rollback precautions](docs/releases/v0.1.1.md#upgrading-and-rolling-back)
before returning to v0.1.0.

Calltrix keeps existing accounts unchanged and never switches to a weaker
mode after an error. **Security unknown** means the app could not confirm
the call's protection. Your provider can access the audio even with SRTP.
See [certificate and account setup](docs/COMPATIBILITY_MATRIX.md#connection-setup)
if registration or calls fail.

## Features

- IPv4 SIP registration over UDP, TCP or TLS and basic call handling
- A separate incoming window with Answer, Decline and Transfer. If it cannot
  open, the main app shows recovery controls.
- Active call controls (hold, mute, and SIP INFO DTMF)
- Contacts and call history management
- [My Day](docs/MY_DAY.md) with local SIP sessions, call statistics, hourly activity and reminders
- Messaging and notification support
- Local operator notes with reminders and startup catch-up
- Configurable audio and network settings

## Compatibility and limitations

- G.711 PCMA/PCMU audio with SDES-SRTP or plain RTP
- on outgoing calls, SRTP audio starts after the final answer. Plain RTP
  can play early audio before answer. The microphone waits for answer in
  all modes
- DTMF through SIP INFO only
- Messaging requires an online account. Incoming messages are limited to
  dialable senders in its SIP domain. Use a separate account to change the
  server, port, SIP transport or identity once the account has messages.
- no optional SRTP, DTLS-SRTP, ICE, STUN or outbound proxy routing
- no unattended automatic answer, automatic forwarding, local call recording,
  video calls or conference mixer
- blind REFER transfer for connected or held calls, with provider
  interoperability still to be verified. Attended transfer is unavailable
- new incoming SIP requests must arrive over the account's TCP or TLS connection
  or, for UDP registrations, from the resolved registrar IP. They must target
  the registered account or its Contact address

An attacker on an untrusted network could observe or tamper with plain SIP or
plain RTP. Registrar IP checks cannot authenticate a peer. See the
[compatibility matrix](docs/COMPATIBILITY_MATRIX.md) for the full limits.
Windows x64 is the only packaging target for this alpha. Compatibility with
specific Windows builds, SIP providers and audio devices still needs testing.

## Development

The React UI lives under `src/`. The Rust runtime, SIP signaling and RTP
audio pipeline live under `src-tauri/src/`. Review the
[development prerequisites and checks](CONTRIBUTING.md) before starting.
For a fresh development profile, run these commands in PowerShell from
the repository root with a new destination directory.

```powershell
npm.cmd ci
$env:CALLTRIX_DEVELOPMENT_PROFILE = Join-Path $env:TEMP "calltrix-dev-profile"
./scripts/New-DevelopmentProfile.ps1 -ProfilePath $env:CALLTRIX_DEVELOPMENT_PROFILE
npm.cmd run tauri dev
```

Reuse the environment variable and profile for later sessions. The helper
refuses an existing directory. Release builds ignore this variable.

### Build Windows packages

Follow the [Windows build instructions](docs/RELEASE_PROCESS.md#local-reproduction)
from a fresh checkout. The final step creates `src-tauri/target/windows-packages/`
with the installer, portable ZIP, checksums and release manifest.

Both packages include the [MIT license](LICENSE) and
[third-party notices](THIRD_PARTY_NOTICES.txt). Normal builds use the MP3
files in `public/sounds/`. To regenerate the four call progress tones, install
FFmpeg with `libmp3lame` and run `node scripts/generate-sounds.mjs`. The script
leaves the bundled incoming ringtone (`incoming.mp3`) unchanged.

## Help and project documentation

- [Support](SUPPORT.md) · [Private security reporting](SECURITY.md)
- [Dialer and calls](docs/DIALER_WORKFLOW.md) · [Operator notes](docs/OPERATOR_NOTES.md)
- [Contributing](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Maintainers](MAINTAINERS.md)
- [Architecture](docs/ARCHITECTURE.md) · [Testing](docs/TESTING_STRATEGY.md) · [Changelog](CHANGELOG.md) · [Roadmap](ROADMAP.md)
