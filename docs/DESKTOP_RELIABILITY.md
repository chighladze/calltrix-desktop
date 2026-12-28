# Desktop reliability

The Windows candidate uses G.711 with [three connection settings](../README.md#connect-a-test-account).
Device and provider compatibility still require manual qualification.
Video, conference mixing, remote diagnostics and automatic updates remain
outside this alpha.

## Calls and audio

Decline applies only while an incoming call is ringing. Once the SIP engine
starts answering, a delayed Decline from either window cannot interrupt setup
or end the conversation. If setup fails and the call rings again, the operator
can retry Answer or choose Decline. Hang up still ends an established call.

For an incoming call over UDP, Calltrix enables audio once the local socket
accepts the complete `200 OK` datagram. Over TCP or TLS, Calltrix waits for the
matching ACK on the same connection before enabling audio. This also applies
when the peer sends a re-INVITE over that stream. SDP determines which audio
directions can start.

When you answer manually, the microphone and speaker mute settings apply
from the first frame.
If storage denies access to the microphone preference, the answering window
defaults to a muted microphone. Changes that cannot be saved apply only in
the window where they were made. Muting the microphone still allows RTP
carrying silence.

An outgoing UDP INVITE retries after 500 ms with a doubling interval
(Timer A). With no matching response, that attempt times out at 32 seconds
(Timer B). A matching provisional response stops both timers. A challenge
starts a new transaction. The original 64-second setup deadline still
applies across provisional responses and authentication retries. Device
preparation happens before this signaling deadline starts. TCP and TLS keep
the deadlines and omits UDP transaction retries.

Outgoing calls start with both RTP directions closed. Compatible SDP in a
`183 Session Progress` can enable reception of early audio for plain RTP.
Required SRTP waits for the final answer in both directions. Transmission
requires a successful final answer with compatible SDP that permits it.
An initial authentication retry closes early media until the new attempt
negotiates it. RTP must come from the IP advertised in SDP. Calltrix can
learn a new source port on that IP after validating consecutive packets.

For up to 32 seconds, a call can retain up to eight recent INVITE ACKs.
A matching duplicate final response can trigger another ACK even after
an authentication retry or hold request has replaced the original INVITE.
Replaying the ACK leaves the current transaction and media unchanged.

After answering an INVITE or re-INVITE, Calltrix repeats its `200 OK` until
a matching ACK, dialog termination or a 32-second timeout. Retries start
after 500 ms and double up to four seconds. A timeout ends the active call
and starts BYE. Local hangup during this wait stops media immediately and
defers BYE until ACK or timeout. A simultaneous remote BYE ends the wait.
Overlapping re-INVITEs get `491 Request Pending` while the ACK is outstanding.
Hold, resume and blind transfer must wait for the ACK.

For tracked incoming calls, a decline or cancellation ends the local call
immediately. On UDP, Calltrix repeats the final INVITE response, such as `486` or
`487`, until the matching transaction ACK or the 32-second timeout. This
timeout sends no BYE and does not add another history entry.

Hold/resume waits for its SIP response. Refusal restores the previous state.
A timeout or 408/481 ends the dialog. UDP BYE/CANCEL retries are bounded
and correlated to their transaction. Local hangup
releases media immediately. Only a peer response can confirm remote
termination. Existing dialogs can receive valid termination after Offline,
without admitting new calls.

Losing a TCP or TLS connection ends its calls. Only loss of the registration
connection clears the local registration. A mixed account keeps its UDP
registration when the additional TCP connection closes.
The registrar may still have the old binding. You can reconnect the same
account with the same transport, server, port and SIP identity. To switch
accounts or transports, wait for any unconfirmed binding to expire.

The dialer and Settings share one native account switch. A selection made
during a status change waits for that command to finish. Removal requests
set both `Expires: 0` and `Contact` parameter `expires=0`, including on
authenticated retries. This lets a registrar that echoes only the contact
confirm removal.

If a removal response still lists the contact, Calltrix waits briefly and
queries the same registrar once. This [binding query](https://www.rfc-editor.org/rfc/rfc3261.html#section-10.2.3)
omits both `Contact` and `Expires`. It cannot remove other devices. The
original account stays selected if the server cannot confirm removal.
A positive or ambiguous lifetime on the same contact keeps the next account
offline. Select **Retry** to repeat the request to go offline. The
dialer status tooltip and the account card in Settings show the reported reason
when available, such as a timeout, a SIP refusal code, or a contact still listed
by the registrar. An active dialog can still receive its BYE.

The initial audio setup wait is limited to ten seconds. If two session
opens or shutdowns are unfinished, a new open returns a busy error.
Calltrix can stop processing audio while the driver is still closing.
A hung driver can keep the device busy until restart.

Microphone/output workers detect device errors and stalled callbacks, release
the old stream, and retry with bounded cadence. Default selection follows the
OS device; explicit selection stays pinned and never silently falls back. A new
stream becomes active only after its callbacks progress. Mute/hold/gain survive
replacement. Identical device names and drivers that block still need hardware
testing. Standalone meters/loopback support F32/I16/U16 and yield audio ownership
to calls. A failed initial loopback start stays off until the user retries;
an already running loopback may recover automatically. Local ringback continues
through SDP-only early state until accepted
RTP starts, or until the call state ends it.

Audio issue codes and active device names are available in local Call Quality.
The diagnostic export includes only closed issue codes and device counters, not
device names. No audio samples or remote delivery are added.

## Windows and history

Incoming windows wait for native creation and React readiness, use bounded
cleanup/retry, and retain URLs containing only the call ID. A ringing call opens
beside the visible Calltrix window when a monitor has room. If necessary
it can overlap the main window, including when maximized. It stays inside
the work area and avoids other call windows. Only the first reveal requests
focus, and only if **Bring to Front on Incoming Call** is enabled.

On Windows, the ringing card stays above ordinary windows. Recovery checks
restore it if Windows hides or minimizes it or removes its topmost status.
These checks do not request keyboard focus. Opening the transfer keypad
keeps the same window alive. The card closes when the call is answered,
declined or redirected, or when the caller hangs up.

The main window matches each WebView label to its parent window label.
If the display layout is changing when the card first opens, Calltrix
tries the same window again after 250 ms without reactivating the main
window. A visible card stays open during short bursts of resize events.
The layout must remain unusable across checks at least 1.5 seconds apart
before Calltrix moves the controls into the main window.

To replace a missing card, Calltrix must miss it on two snapshots and
confirm that the native window for that call is unavailable. A temporary
error reading the monitor or the list of WebViews cannot close a live card.
After a reload, the main window
reuses a surviving incoming card and rechecks its position. Moving, resizing
or restoring the main window also triggers a position check. While Answer is
pending, Calltrix defers moving the card into the main window. If the card
reports a pending action and disappears, Calltrix restores the controls in
the main window after a native check confirms the card is gone and a fresh
snapshot requested after the first miss shows the call is ringing. Recovery never
replays the action or clears a command still pending in the main window.

If no work area can fit the call or the window fails to open after a retry,
a recovery card offers Answer, Decline and Transfer above the current tab
or in its open dialog for the rest of
that ringing call. This includes Call Number, History Settings and Call Details
in Call History. When **Bring to Front on Incoming Call** is enabled, Calltrix
also requests restoration of the minimized main window if the card fails to open.

Closing the main window ends the session even if an incoming window is
open or still loading. Closing an incoming window leaves the main app
running. **Startup recovery** can appear if Calltrix could not verify
the last shutdown or write its startup record. Check the current calls
and audio devices. Dismissing the notice leaves calls and settings intact.

Main-window recovery rejects minimized or offscreen saved positions. A renderer
error boundary offers a reload action that does not request a SIP or media reset.
In-call reload and keyboard focus still require manual desktop testing.

History is durably staged before admission to a bounded worker queue. Temporary
commit failures are retried; staged records survive restart and replay once.
Migration 3 adds `pending_call_history` without rewriting existing history.
Migration 4 adds an optional report of up to 32 KiB. Intake, disk work and
recovery run separately from the SIP event bridge. The history worker also
retries staged rows in bounded batches during the same launch when SQLite
becomes available again. The shared staging quota includes report bytes.
If only the history row fits the remaining quota, the row is saved on its own.
Delete/clear removes pending and committed rows together and is
coordinated with the complete staging/retry handoff; duplicate terminal events
are suppressed once staging commits. The in-memory worker queue holds 64 jobs;
the durable staging store holds at most 4096 records / 8 MiB, with each record
limited to 64 KiB. Initial disk failure or capacity exhaustion can still prevent
saving. Failed saves are not declared
successful. The frontend refreshes after committed changes and rejects stale
responses. Search applies to the loaded history, not an unbounded database scan.
Locally rejected incoming calls are shown as declined rather than missed.

Recovery, incoming-call action and Notes window notices share one compact
notification region. Pending/unconfirmed call actions stay visible; other
notices can be inspected and dismissed separately. Closing a notice only
changes its local presentation. Repeated snapshots of the same incident do
not reopen a dismissed notice; a new attempt has its own notice. Completed
transient notices are bounded during long sessions. Dial input is cleared
after an outgoing call only if the field still belongs to that call; later
user edits remain intact.

## Local troubleshooting

Open **Call History → Call details → View call report** for an individual
completed call. The report shows UTC start, connection and end times, the
client's observed end reason, a received SIP response code when applicable,
and the initial answer ACK status for an answered incoming call. A received
BYE identifies the peer's SIP request. Remote operator intent and PBX hangup
causes require independent PBX evidence. A missing ACK can end an active
call with a signaling timeout. A late ACK does not change a saved report.

New reports show the source of the answer attempt and of the event that ended
the call. These distinguish the main window, incoming window, answer hotkey,
SIP peer and application-driven cleanup. When an operator retries an answer
after a failed attempt, the report keeps the source of the new attempt.
Repeating Answer on an established incoming call succeeds without reopening
audio. The furthest stage records observed setup progress, such as ringing,
negotiated early audio, preparation of the answer, connection or receipt of
the initial answer ACK. Ringing on an incoming call means the local client
entered that state. On an outgoing call it means the client received SIP 180.
The end reason remains visible alongside that stage.

The report counts received and sent audio RTP packets and observed missing
audio frames separately before and after the client accepts an outgoing
call's final answer or the local transport accepts the incoming answer.
The receiver
counts missing frames when it detects a gap. A zero means the client read
that counter. A phase with no observations is shown as unavailable.
A call that ended before answer has no conversation phase. If a call ends
while audio devices are still opening, only measurements available to the
call at that point can be saved.
Reports saved by earlier versions retain their combined counters.

The **RTP after answer** table shows the optional `rtpStartup` section of a
version 2 report. All times use the same local answer boundary as the phase
counters. An absent section means startup measurements are unavailable, as
in older reports or calls that ended before answer.

- `connectedDurationMs` measures elapsed time from answer to local teardown,
  including time on hold. `rxExpected` and `txExpected` reflect the negotiated
  directions at answer and stay fixed through later direction changes.
- `firstRxMs` measures the delay until the jitter buffer first accepts audio
  RTP after answer. `firstTxMs` measures the delay until the local UDP socket
  first sends a complete audio RTP packet. A delay of `0` means the first
  millisecond. A value of `null` means no such packet was observed before teardown.
- `rxPacketsFirst3s` and `txPacketsFirst3s` count those packets from answer
  up to but excluding 3000 ms, or until the call ends if sooner. A zero
  count can coexist with a first packet at 3000 ms or later.

For the same call leg and interval, compare Calltrix TX with Asterisk RX
and Calltrix RX with Asterisk TX. A local send cannot confirm remote delivery.
Packet counts alone cannot establish that either party heard speech.

While media is negotiated or RTP traffic is observed, the client keeps up to
37 samples covering the last three minutes. They contain accepted inbound RTP packets, transmitted
packets, callback and network-gap counters, expected media directions, hold,
mute and audio issues observed during each reporting interval. The last measurement is marked
final only when the client sampled the media session at teardown. A call
that ended before audio was established can have no measurements.

The application version, optional source revision, SHA-256 fingerprint of
the desktop executable when readable, and launch UUID identify the running
client. The history row and report share a durable handoff. Deleting the row
or clearing history also removes its stored report. Earlier history has no
report. **Export report as JSON** writes a private file in the active profile's
`logs/diagnostics` folder and shows its path. Repeated exports of one call
replace the same file. Exported copies are managed separately from history.
The report contains technical observations only. Names, phone numbers, SIP
addresses, device names, credentials, raw messages and audio are excluded.

Start/end markers contain a random launch UUID only. An incomplete marker is an
observation of interruption, not proof of a crash. Panic observations keep no
payload, stack, path or exception text. Runtime and audio summaries are included
in the existing manual local diagnostics export; logging remains opt-in.

## Isolated development profile

Create a fresh profile from the repository root:

```powershell
./scripts/New-DevelopmentProfile.ps1 -ProfilePath "$env:TEMP/calltrix-dev-profile"
$env:CALLTRIX_DEVELOPMENT_PROFILE = "$env:TEMP/calltrix-dev-profile"
npm run tauri dev
```

The helper refuses an existing destination. A validated profile marker selects
separate data, WebView storage, application identity and a per-profile credential
namespace. Credentials are never copied. Normal launches preserve existing
identifiers and keychain names; release builds ignore the profile variable.
Remove the environment variable to return to the normal development launch.
Retain the marker when reusing a profile so its credential namespace stays stable.

## Verification and rollback

Follow the [testing strategy](TESTING_STRATEGY.md) and record the
[manual checks](COMPATIBILITY_MATRIX.md#manual-evidence-required-per-release)
for each candidate.

Run the normal frontend/Rust gates and `npm run release:check`. The latter checks
six application version fields and installed dependencies against the lockfile.
`npm run release:snapshot -- <new-directory>` creates an explicit source snapshot
from a clean tree by default; `--allow-dirty` must be supplied to include
working-tree and unignored untracked files. Inspect copied content before sharing.
The helper does not publish, sign, install, or qualify a release.

Before downgrade, drain pending history and back up the application database:
older binaries do not replay pending rows and do not understand declined history.
Do not remove the pending table or rewrite existing migration numbers. Production
credential migration policy remains governed by ADR-0004. Maintainer review and
real PBX, loss/reordering, device hotplug, mixed-DPI, installer and recovery tests
are required before a release claim.
