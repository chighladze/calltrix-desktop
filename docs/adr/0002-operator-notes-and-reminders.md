# ADR-0002: Local Operator Notes And Reminders

- Status: Proposed
- Date: 2026-07-20
- Owners: Calltrix maintainers
- Related: Operator notes and reminder feature request

## Context

An operator needs to capture an agreement or follow-up while handling a call,
optionally attach the caller context, and receive a reminder at a chosen local
date and time. The reminder must remain visible until the operator completes,
reschedules, or deletes the note. If Calltrix was not running when the reminder
became due, the overdue reminder must be surfaced on the next launch.

Contact notes cannot represent this workflow: they have no independent
lifecycle, due time, completion state, or reliable startup recovery. A frontend
timer is also insufficient because webviews may be throttled or destroyed and
multiple windows would create competing sources of truth.

The currently packaged desktop notification implementation does not provide a
durable operating-system schedule while Calltrix is closed. Supporting exact
closed-application delivery would require a separate Windows background task or
service decision, installer changes, and additional privacy and lifecycle
review.

## Decision

Calltrix will implement notes and reminders as a local, Rust-owned application
domain:

- SQLite stores operator notes in a forward-only migration. A note contains a
  required plain-text body, an optional canonical UTC reminder time, created and
  updated timestamps, an optional completion timestamp, a reminder-attempt
  timestamp, and optional caller/source context.
- Completion is derived from the completion timestamp. A reminder is due while
  the note is incomplete and its reminder time is at or before the current UTC
  time.
- Notes have independent retention. Clearing call history, deleting a contact,
  or deleting an account does not silently delete a note. Completion is not
  deletion; deletion is an explicit user action.
- A single scheduler owned by Rust application state performs an immediate
  startup reconciliation, wakes after note mutations, and periodically
  rechecks wall-clock time so suspend, resume, and clock changes are recovered.
  It atomically claims newly due reminders before releasing the database lock.
- Changing or removing a reminder resets its notification-attempt state. Editing
  only note text, completing a note, or reopening it does not re-arm an already
  attempted reminder.
- Scheduler events are invalidation signals containing counts only. Each webview
  refetches canonical state after an event and on initial load; events are not
  treated as durable storage.
- A best-effort operating-system notification is emitted only when the existing
  notification setting permits it. Its title and body are generic and never
  contain note text, caller identity, a number, SIP data, an account, or an
  identifier. The in-app overdue indicator is independent of OS notification
  permission or delivery.
- While Calltrix is closed, no process remains solely to dispatch reminders.
  Overdue, previously unattempted reminders are claimed and surfaced when the
  application next starts.

The Notes UI is a singleton Tauri window with the fixed label `notes`. Opening
Notes creates it or shows, restores, and focuses the existing instance. It uses
a dedicated least-privilege capability rather than the main window's complete
command set. Closing Notes destroys only that webview and does not stop SIP or
the reminder scheduler.

On its first open, the Notes window is placed beside the left edge of the main
window when the current monitor has enough space, with a non-overlapping
right-side fallback. Later opens restore the last position saved when Notes
closed or the application shuts down normally. A forced termination can lose
the most recent move. The position is private local UI state, contains no note
or caller content, and is constrained to an available monitor work area so a
removed monitor or DPI change cannot leave Notes inaccessible.

Rust is the sole owner of Notes-window position persistence and recovery. The
main webview's local position bootstrap is label-scoped to `main` and must
neither read nor overwrite the Notes position.

The Notes window has a session-only pin control. The backend sets
always-on-top only for the calling `notes` window after checking its label. The
main window and incoming-call windows cannot use that command.

Caller context for a new draft is placed in backend memory before the Notes
window is focused. The Notes window then consumes it through typed IPC. Caller
data is never placed in a window URL, hash, event payload, log, diagnostic, or
notification.

The main title bar contains a Notes toggle next to Settings. Its gray/blue
pressed state follows the backend-owned Notes window lifecycle, while a separate
yellow circular indicator shows the number of incomplete due reminders and
remains until those notes are completed, rescheduled, or deleted. Toggling an
open window requests the Notes UI close flow so unsaved-draft confirmation is
preserved. Active-call and call-history entry points may open the same singleton
Notes window with typed source context.

Sensitive SIP runtime events are delivered only to the `main` webview. The
Notes webview receives only count-based Notes invalidation and reminder events,
plus its own window-lifecycle requests; it cannot subscribe to call, account,
message, or media state through this feature.

## Alternatives Considered

### Reuse contact notes

Rejected because contact notes are tied to contact editing and have no reminder,
completion, overdue, or recovery semantics. Calls can also involve numbers that
are not saved as contacts.

### Store notes in frontend state or local storage

Rejected because it would duplicate the Rust/SQLite source of truth, provide
weak validation and migration behavior, and make cross-window synchronization
and recovery unreliable.

### Use one frontend timer per window

Rejected because webview timers can be throttled, the Notes window may be
closed, and multiple timers create races and duplicate notifications.

### Add an OS scheduler or background service

Deferred. It could deliver while the application is closed, but requires
platform-specific installer, permission, security, upgrade, and removal
behavior that is disproportionate to the requested running-app plus startup
catch-up scope.

### Put Notes inside the main route hierarchy

Rejected as the only interaction because the operator needs to keep Notes
visible beside the softphone and optionally above other windows. The main
window still exposes the status indicator and entry points.

## Consequences

The feature has one durable state owner and behaves consistently whether the
Notes window is open or closed. Startup fetches recover missed events, and the
yellow indicator remains truthful even if the OS suppresses a notification.

The database migration, scheduler lifecycle, new IPC commands, events, and
capabilities increase the test and maintenance surface. A notification is a
best-effort attempt rather than proof that the operating system displayed it.
There is a small crash window after a reminder is claimed and before the
notification is shown; the persistent in-app overdue indicator still recovers
the reminder on the next launch.

Exact delivery while Calltrix is closed is explicitly out of scope. This ADR
must be superseded before a background service or OS scheduler is introduced.

Closing the whole application destroys the Notes window as part of application
shutdown. That shutdown path does not wait for the Notes dirty-draft
confirmation flow, so unsaved editor text is discarded. This behavior is
documented in the user guide; changing it requires coordinating main-window
shutdown before the `Destroyed` lifecycle event.

## Security And Privacy

Notes and caller context are sensitive local user data. Commands validate
lengths in characters and UTF-8 bytes, reject unsupported control characters,
bound list and storage operations, parse explicit RFC3339 timestamps, and return
stable errors that do not echo submitted content. SQL remains parameterized and
owned by `db.rs`.

Note content and caller data must not be logged. Notification payloads and
cross-window invalidation events contain no content or identifiers. React
renders the body as plain text.

The Notes window receives only the commands and core window permissions it
needs. Incoming-call windows receive no Notes access. Pin, minimize, and close
commands verify that their caller is the fixed `notes` window.

Notes use the existing unencrypted local SQLite database and therefore inherit
its host-compromise limitations. Deleted content may remain in SQLite free
pages, filesystem backups, or a retained corruption backup. The UI and
documentation must not claim secure erasure or encrypted-at-rest storage.

## Compatibility And Migration

Migration 2 adds the notes table and indexes without changing existing SIP,
media, settings, contact, history, or message contracts. Timestamps are stored
as canonical UTC and displayed in the current local timezone.

An older binary ignores the added table. Rolling back the executable must leave
the table and migration record intact; down migrations and destructive table
drops are prohibited. During that rollback, existing Notes data remains on disk
but is inaccessible until the Notes-capable version is restored. Database
corruption recovery must describe replacement of local application data rather
than only call history.

The initial supported guarantee is Windows-first: reminders fire while the
application is running and overdue reminders are reconciled on the next launch.
Other desktop platforms require their normal project validation before a
delivery claim is made.

## Validation

Automated coverage must verify:

- fresh and legacy database migration and migration idempotence;
- note CRUD, completion, reopening, deletion, filtering, and persistence;
- validation boundaries for content, context, timestamps, pagination, and
  quotas;
- due detection, atomic claiming, re-arming after reschedule, startup catch-up,
  and coalescing of multiple overdue reminders;
- Rust and TypeScript serialization against a shared contract fixture;
- typed API wrappers and privacy-safe event payloads;
- a single Notes window, caller-label checks, and least-privilege capabilities;
- yellow indicator refresh after mutations and events;
- local-time conversion, invalid local times, and frontend interaction states.

Manual Windows validation must cover installed-build notifications, minimized
and focused states, application restart after a missed due time, sleep/resume,
clock, timezone, and daylight-saving transitions, OS-disabled notifications,
multiple overdue notes, pin behavior, dirty-draft close through the title bar
and `Alt+F4`, main-application shutdown, mixed-DPI and removed-monitor recovery,
and closing each window independently.

Before this ADR is accepted, a human maintainer must review the forward-only
migration, independent retention policy, least-privilege capability set,
main-only SIP event boundary, whole-app dirty-draft policy, and rollback
consequence described above.

## Rollback

Remove the frontend entry points, Notes window, commands, events, and scheduler,
then stop registering their capabilities. Leave migration 2, its table, and user
data in place so rollback is non-destructive. The rolled-back executable cannot
view or remove those retained notes; restore a Notes-capable build to regain
access. A later accepted ADR may provide an explicit export or deletion workflow
before data removal.
