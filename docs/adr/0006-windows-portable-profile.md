# ADR-0006 Windows Portable profile

- Status: Proposed
- Date: 2026-12-14
- Owners: Calltrix maintainers
- Related: [Single-instance lifecycle](0003-single-instance-desktop-lifecycle.md),
  [Credential references](0004-versioned-keychain-credential-references.md)

## Context

A user wants to move settings, contacts and history with the application.
The installed edition must keep using its original Windows profile and
credential service. Running a ZIP of the installed executable would reuse
that profile. Checking for a marker beside every installed executable would
let a stray file switch the application to a different storage location.

## Decision

A separate Windows x64 build embeds `com.calltrix.app.portable` via a
Tauri configuration override. Rust selects the profile before Tauri starts.
The executable directory determines the location of `data/`. A new empty
profile receives a random UUID in `data/portable.id`. That ID scopes both
the single-instance plugin and the credential service. Installed builds
and explicitly selected debug profiles retain their existing identities.

The settings manager, SQLite, recovery files, launch markers, opted-in logs
and diagnostics use the same resolved data directory. WebView2 receives
`data/webview` through a process-local override so the main window, Notes
and dynamically created popups can share local preferences. Windows and
Tauri can still create system metadata or an empty local directory. Files
a user explicitly exports go to that user's chosen destination.

## Consequences

A second launch of the same profile should activate its existing window.
Copies that keep the ID share a credential namespace on the same account.
Distinct profiles can run alongside the installed edition and compete for
audio devices or registration. Avoid using the same account concurrently.

## Security and privacy

Only use a trusted, private, writable folder. Startup checks local storage,
redirected directories, active files and private atomic creation. An invalid
identity or inaccessible location stops startup without using installed
data. These checks cannot protect a folder that another process can modify
during execution. Keep backups and media encrypted. Database contents and
profile files have no application-level encryption.

The existing keychain implementation stores passwords separately from the
folder. A missing credential requires re-entry. Replacing a credential on
one PC changes the profile's reference, so returning to another PC can
require re-entry again. Old vault entries can remain on the previous host.
Deleting the folder does not clear Windows credentials.
Older account files and retained originals can contain passwords. Protect
the entire profile during transfer and follow the
[account recovery precautions](../SECURITY_MODEL.md#account-recovery).

## Compatibility and migration

There is no automatic import, database schema change, renderer permission
change or new IPC. Keep all of `data/` when replacing the executable.
Private writes rely on Windows file protections and hard links. Use NTFS.
A different Windows user can lack access to the original files. Follow the
[transfer instructions](../../scripts/portable-readme.txt).

## Validation

Run `cargo test --lib profile::` and the Rust quality gate. Test the ZIP
allowlist with `npm run release:check`. Use a synthetic profile to check
the [packaged Windows scenarios](../RELEASE_PROCESS.md). Check WebView2
state for all windows, duplicate launch, and the round trip between two
different Windows users. Verify that no secret is in the transferred files.

## Rollback

Withhold the portable package and keep the installed build available.
Back up the entire closed folder before an upgrade. Restore a matching
portable executable and profile backup together if rollback is necessary.
Keep the current profile separate to preserve newer local data.
