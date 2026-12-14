# ADR-0003: Single-Instance Desktop Lifecycle

- Status: Accepted
- Date: 2026-07-27
- Owners: Calltrix maintainers
- Related: [Desktop reliability](../DESKTOP_RELIABILITY.md)

## Context

Starting more than one Calltrix process can create competing SIP, media,
database, and logging lifecycles. A normal second launch should instead activate
the existing main window without initializing another application runtime.

This behavior needs to use the Tauri application identity
`com.calltrix.app`, preserve the Windows-first release boundary, and avoid
turning second-launch arguments or the working directory into a new data or
logging surface.

## Decision

Calltrix uses the official `tauri-plugin-single-instance` v2 plugin on desktop
targets. The plugin is registered before every other plugin so normal secondary
launches are intercepted before Calltrix application setup. Instance identity
comes from the `com.calltrix.app` identifier in `src-tauri/tauri.conf.json`.

The second-launch callback does not inspect, store, or log the supplied argument
list or working directory. It activates the existing main window in this order:

1. show;
2. unminimize;
3. focus.

The callback always marks activation pending. An `Arc<AtomicBool>` retains that
request until application setup has applied startup window settings, including
`start_minimized`; setup then consumes the request and activates the window.
Callbacks received after startup window settings are applied consume the
request and attempt activation immediately.

The decision does not change frontend or Rust IPC, Tauri capabilities,
persistence, SIP signaling, or media behavior. It does not enable automatic
updates.

## Alternatives Considered

### Implement an OS-specific mutex and activation channel

Rejected. Calltrix would need to own and maintain separate process discovery,
locking, and interprocess activation implementations for each desktop platform.

### Reject the second launch without focusing the existing window

Rejected. Silent rejection gives no useful feedback when the existing window is
minimized, hidden, or behind another application.

### Allow multiple application instances

Rejected. Independent processes could compete for SIP registration, audio
devices, persisted state, and log files.

## Consequences

Normal secondary desktop launches activate the existing main window instead of
running a second Calltrix application setup. Multiple activation requests that
arrive before startup window settings are applied are coalesced by the pending
boolean flag.

The desktop runtime gains one official Tauri plugin dependency. Calltrix does
not use second-launch arguments or the working directory for deep links, file
opening, or other activation behavior.

Single-instance coordination and window activation are best effort. OS
interprocess-communication failures, launches during startup or shutdown, and
platform focus-stealing restrictions can prevent the existing window from being
activated. The plugin reduces normal duplicate launches; it is not a SIP,
media, or data-integrity safety lock.

`tauri-plugin-single-instance` 2.4 uses D-Bus on Linux. Any future Snap or
Flatpak packaging must review confinement, session-bus access, manifest
permissions, and native activation behavior before support is claimed.

## Security And Privacy

The plugin callback receives the secondary launch argument list and working
directory, but Calltrix itself ignores them. It does not inspect, persist, or
log either value.

No new Tauri IPC command, capability permission, external service, telemetry,
or persisted data is introduced. Registering the plugin first limits normal
secondary launches from reaching Calltrix SIP, media, database, or logging
initialization.

## Compatibility And Migration

The dependency and registration are compiled only for Windows, macOS, and Linux
desktop targets. This does not expand the accepted Windows-first release
boundary or claim macOS or Linux release support. Mobile builds do not register
the plugin.

There is no SIP/provider, IPC, or persisted-data migration. The instance
identity follows the existing `com.calltrix.app` application identifier;
changing that identifier would create a separate instance namespace.

Linux behavior depends on D-Bus in plugin version 2.4 and requires packaging
review for sandboxed formats. Automatic updates remain outside this decision.
Native macOS and Linux single-instance behavior remains unverified under the
Windows-first release scope.

Side-by-side builds that retain `com.calltrix.app` share an instance namespace
and exclude each other. A binary without the plugin and a newer binary with the
plugin are not mutually protected. All Calltrix processes must therefore be
stopped before an upgrade or rollback.

## Validation

- Rust formatting, linting, and tests must pass with the desktop dependency and
  conditional plugin registration.
- Review must confirm that the single-instance plugin remains the first
  registered plugin and that callback arguments and working directory are not
  inspected, stored, or logged by Calltrix.
- A Windows built-executable smoke test must launch Calltrix twice and verify
  that only the original application runtime remains and its main window is
  shown, unminimized, and focused.
- The Windows smoke test must also cover a minimized main window and a second
  launch during startup to exercise pending activation.
- macOS and Linux native behavior remains unverified and requires platform
  evidence before either platform is claimed as supported.

Development-mode launches alone are not sufficient evidence of native
single-instance behavior.

## Rollback

Remove the single-instance plugin registration, its Cargo dependency, and the
pending activation flag and setup consumption. No IPC or persisted-data rollback
is required. Stop all Calltrix processes before deploying the rollback because
the plugin and pre-plugin binaries do not mutually exclude each other. Rolling
back restores the possibility of multiple simultaneous Calltrix processes.
