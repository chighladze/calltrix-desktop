# Security Model

## Assets
- SIP account credentials
- Contacts, call history, messages, operator notes and live call audio
- User settings, diagnostics, local state and backups

## Threats
- Credential leakage through logs or weak local storage
- Over-privileged desktop capabilities
- Dependency supply-chain compromise

## Privacy policy

### Data on your device

The installed edition keeps your profile under your Windows user account.
Portable keeps its profile in `data/` beside the executable. Settings, account
details, contacts, call history, messages, notes and call quality reports can
contain sensitive data. Calltrix does not encrypt these files. Protect the
profile, backups and any exports. Local call recording is disabled in the
Windows alpha.

Windows stores SIP passwords separately in its credential vault. Each new
Portable profile gets its own credential namespace. Copies that keep the same
profile ID can share credentials on the same Windows account. Moving or
deleting a folder does not transfer or erase passwords. See the
[Portable instructions](../scripts/portable-readme.txt).

### Traffic when you use a SIP account

When you connect an account, DNS lookups can reveal the server name.
Calltrix exchanges registration and authentication messages with your SIP
server. Registration refreshes and configured keep-alives can continue while
you are online, even between calls.

Calls and messages send addressing information and signaling to your SIP
service. A message includes its text. During calls, RTP carries audio to
and from the negotiated media endpoints. The alpha uses unencrypted SIP
and RTP. Use a trusted test network and avoid sensitive conversations,
messages and PINs. Check the [compatibility limits](COMPATIBILITY_MATRIX.md)
and your provider's data practices.

### Diagnostics and the Windows runtime

Calltrix keeps its launch diagnostics and call quality reports locally.
The alpha has no Calltrix telemetry or crash upload service. Review diagnostic
exports before sharing them and follow the [support guide](../SUPPORT.md).

The installer can download Microsoft Edge WebView2 if it is missing.
WebView2 collects required diagnostics and can send crash reports to Microsoft.
Windows diagnostic settings govern optional data. See Microsoft's
[WebView2 privacy documentation](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/data-privacy)
and [Privacy Statement](https://www.microsoft.com/en-us/privacy/privacystatement).

## Engineering controls
- Review Tauri capabilities for least privilege and follow the
  [logging policy](SECURITY_LOGGING_POLICY.md).
- The [security workflow](../.github/workflows/security.yml) checks repository
  history for potential secrets and scans dependencies for known advisories.
- Report vulnerabilities through the [private reporting process](../SECURITY.md).

## Non-goals
- Perfect anonymity of SIP metadata in provider infrastructure.
- Defense against compromised host OS.
