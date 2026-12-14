# Calltrix

Calltrix is a free, [MIT-licensed](LICENSE) desktop SIP softphone built with
Tauri, Rust, React and TypeScript. It connects to your existing SIP account
for voice calls and messages.

**Windows x64 alpha.** The [v0.1.0 release notes](docs/releases/v0.1.0.md)
are a draft. The candidate packages are unsigned. Windows may warn you when
you run them. This alpha uses unencrypted SIP and RTP. Test on a trusted
network with a test account and avoid sensitive calls, messages and PINs.

## Choose a Windows package

| Package | How to use it | Where data lives |
| --- | --- | --- |
| `Calltrix-0.1.0-x64-Setup.exe` | Run the NSIS installer for your Windows user. | Your Windows user profile |
| `Calltrix-0.1.0-x64-Portable.zip` | Extract the entire folder to a private, writable local NTFS drive and run `Calltrix.exe`. | A separate `data/` folder beside the executable |

Both editions use Microsoft Edge WebView2. The installer can download the
runtime if missing. Portable requires it to be present. Before running either
package, [check its SHA-256 digest and review the limitations](docs/releases/v0.1.0.md).

### Calltrix Portable

The first launch creates a fresh profile with its own settings, account
details, contacts, call history, messages, notes and WebView data. The folder
is unencrypted. Protect it and any backups. Windows stores SIP passwords
separately in your credential vault. Close Calltrix before moving the folder.
Keep `data/portable.id` with the profile. On a different Windows account or
computer you may need to enter the passwords again. See the
[transfer and update instructions](scripts/portable-readme.txt) for NTFS
permissions and how to keep your profile when upgrading.

### Code signing policy

The v0.1.0 candidate is unsigned. Signing and publication each need separate
maintainer approval. The [SignPath integration](docs/SIGNPATH.md) is disabled.
See the [release process](docs/RELEASE_PROCESS.md) and the
[privacy policy](docs/SECURITY_MODEL.md#privacy-policy).

## Features

- IPv4 UDP SIP registration and basic call handling
- Active call controls (hold, mute, and SIP INFO DTMF)
- Contacts and call history management
- [My Day](docs/MY_DAY.md) with local SIP sessions, call statistics, hourly activity and reminders
- Messaging and notification support
- Local operator notes with reminders and startup catch-up
- Configurable audio and network settings

## Compatibility and limitations

- G.711 PCMA/PCMU audio with plain RTP only
- DTMF through SIP INFO only
- no TCP/TLS signaling, SRTP, ICE, STUN, or outbound proxy routing
- no unattended automatic answer, automatic forwarding, local call recording,
  video calls or conference mixer
- blind REFER transfer for connected or held calls, with provider
  interoperability still to be verified. Attended transfer is unavailable
- new incoming SIP traffic must originate from the resolved registrar IP and
  target the registered account or its Contact address. Existing dialogs
  retain their own identity and peer checks after registration goes offline

An attacker on an untrusted network could observe or spoof communication.
Registrar IP checks cannot authenticate a peer. See the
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
[third-party notices](THIRD_PARTY_NOTICES.txt). The five call tones in
`public/sounds/` are synthesized locally. To regenerate the MP3 files,
install FFmpeg with `libmp3lame` and run `node scripts/generate-sounds.mjs`.
Normal builds use the included files.

## Help and project documentation

- [Support](SUPPORT.md) · [Private security reporting](SECURITY.md)
- [Dialer and calls](docs/DIALER_WORKFLOW.md) · [Operator notes](docs/OPERATOR_NOTES.md)
- [Contributing](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Maintainers](MAINTAINERS.md)
- [Architecture](docs/ARCHITECTURE.md) · [Testing](docs/TESTING_STRATEGY.md) · [Changelog](CHANGELOG.md) · [Roadmap](ROADMAP.md)
