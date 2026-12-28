# Security Model

## Assets
- SIP account credentials
- Contacts, call history, messages, operator notes and live call audio
- User settings, diagnostics, local state and backups

## Threats
- Credential leakage through logs or weak local storage
- SIP peer impersonation, media interception, tampering and replay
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

### Account recovery

Use a fresh test profile for the alpha. Older account files and backups may
contain passwords. On startup Calltrix moves a corrupt or oversized
`accounts.json` and old `accounts.corrupt-*.bak` files into separate private
`account-recovery-<UUID>` directories in the profile. The original content
remains there as `accounts.json` or `legacy.bak`. These files are unencrypted.
Keep them out of support reports and shared folders. Moving a Portable
profile can also move these files.

If Calltrix reports that an account file was preserved, close the app before
restoring a trusted profile, or explicitly add your test accounts again.
If accounts are locked, close Calltrix, check file access and retry under
the original Windows user with the original credential vault. A failed
migration can leave passwords in the old file. If verification still fails,
start with a fresh profile and re-enter the test credentials there.

An unavailable stored password blocks registration. Re-enter the password
when prompted or restore access to the vault and restart. Downgrading after
migration may also require re-entry. File backups alone cannot restore the
Windows vault. See [proposed ADR-0004](adr/0004-versioned-keychain-credential-references.md).

### Traffic when you use a SIP account

When you connect an account, DNS lookups can reveal the server name.
Calltrix exchanges registration and authentication messages with your SIP
server. Registration refreshes and configured keep-alives can continue while
you are online, even between calls.

Calls and messages send addressing information and signaling to your SIP
service. A message includes its text. During calls, audio travels to and
from the negotiated media endpoints. Use a trusted test network and avoid
sensitive conversations, messages and PINs in every mode.

- **TLS + SRTP** encrypts SIP traffic to the server named in your account.
  Windows verifies the certificate chain and server identity. SRTP
  encrypts and authenticates audio packets. SDES carries the media keys
  inside SIP, so the PBX can read them and other call legs may be
  unencrypted. This mode provides no end-to-end guarantee.
- **TLS only** protects SIP traffic, including MESSAGE text and SIP INFO
  digits on the connection to the server. Anyone who can observe the
  plain RTP stream can hear the audio.
- **UDP + RTP**, **TCP + RTP** and **UDP + TCP** expose signaling, messages,
  digits and audio on the network. TCP does not authenticate the server.
  Source address checks cannot prevent impersonation. New accounts start
  with UDP on port 5060. Select TLS + SRTP when the provider supports it.
  Existing accounts retain their saved mode.

The account setting determines which mode Calltrix requests. There is
no automatic downgrade after a certificate or media negotiation failure.
Check the [connected call label](../README.md#connect-a-test-account)
and your provider's data practices. Network observers can still see
addresses and packet timing. Keep packet captures and raw SIP traces
private because they may contain keys or other sensitive data.

Outgoing messages require the current account registration. Replies and
retries stay with the original account and recipient, even when two accounts
use the same extension. If a delivery result is missing after a timeout or
restart, check with the recipient before retrying. They may already have
received the text.

Once an account has messages, add a separate account to use another SIP
server, port, transport, domain, username or authentication ID. You can
still change the password and display preferences. Changing connection security requires
re-entry of a stored password. A downgrade to an older client may
combine conversations with the same number. Avoid opening the test profile
in older versions.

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
