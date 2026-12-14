# Desktop reliability

The current implementation adds local reliability improvements within the
Windows-first UDP SIP / G.711 release boundary. Device and provider compatibility
still require manual qualification; these changes do not enable encrypted media,
video, conference mixing, remote diagnostics or automatic updates.

## Calls and audio

Decline applies only while an incoming call is ringing. Once the SIP engine
starts answering, a delayed Decline from either window cannot interrupt setup
or end the conversation. If setup fails and the call rings again, the operator
can retry Answer or choose Decline. Hang up still ends an established call.

For incoming calls, Calltrix starts sending and accepting audio RTP only after
the local socket sends the complete initial `200 OK`. SDP determines which
directions can start. RTP does not wait for the ACK. A manual Answer includes
the microphone and speaker mute settings so they apply from the first frame.
If storage denies access to the microphone preference, the answering window
defaults to a muted microphone. Changes that cannot be saved apply only in
the window where they were made. Muting the microphone still allows RTP
carrying silence.

For outgoing calls, Calltrix can accept early audio before the first SDP
response. Sending requires compatible SDP that permits transmission, which
can arrive in a `183 Session Progress` response.

Hold/resume waits for its SIP response rather than treating UDP transmission as
success. Refusal restores the previous state; timeout or 408/481 ends the dialog.
BYE/CANCEL retries are bounded and correlated to their transaction. Local hangup
releases media immediately; it is not proof of remote termination. Existing
dialogs can receive valid termination after Offline, without admitting new calls.
Registration exposes unregistering, confirmed unregistered and unregisterFailed.
The dialer and Settings share one native account switch. The next account
starts registration only after the registrar confirms each previous binding's
unregister request. If a `200 OK` still lists the client's old contact with a
positive or unclear lifetime, the next account stays offline. The user can
retry going offline on the previous account after a failed confirmation. The
dialer status tooltip and the account card in Settings show the reported reason
when available, such as a timeout, a SIP refusal code, or a contact still listed
by the registrar. An active dialog can still receive its BYE.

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
beside the visible Calltrix window when a monitor has room. Saved and random
positions must also leave that window clear. After a reload, the main window
reuses a surviving incoming card and rechecks its position. Moving, resizing
or restoring the main window also triggers a position check. While Answer is
pending, Calltrix defers moving the card into the main window. If the card
reports a pending action and disappears, Calltrix restores the controls in
the main window after two checks find the card missing and a fresh snapshot
requested after the first check shows the call is ringing. Recovery never
replays the action or clears a command still pending in the main window.

If there is no room or the card fails to open after a retry, Answer, Decline
and Transfer appear in the current tab or its open dialog for the rest of
that ringing call. This includes Call Number, History Settings and Call Details
in Call History. When **Bring to Front on Incoming Call** is enabled, Calltrix
also requests restoration of the minimized main window if the card fails to open.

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
causes require independent PBX evidence. The 32-second ACK observation is
diagnostic and does not change the call state.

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
call's final answer or successfully sends the incoming answer. The receiver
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
