# Operator Notes And Reminders

Calltrix can keep private operator notes with an optional reminder. Notes open
in a separate window so an operator can continue using the softphone while
writing or reviewing a follow-up.

## Using Notes

- Select the Notes icon beside Settings in the main title bar. The icon is
  blue while Notes is open and gray while it is closed. Selecting the blue
  icon requests closing Notes; an unsaved draft still requires confirmation.
  The yellow badge is reserved for the number of due reminders.
- The first Notes window opens beside the left edge of the softphone. If you
  move it, Calltrix restores that screen position the next time Notes opens,
  including after a normal application restart. If that monitor is no longer
  available, the window returns to a visible position beside the softphone.
  A forced process termination or power loss can discard the most recent move.
- Select **New note**, enter the note text, and optionally choose a local date
  and time.
- A note started from an active call or call-history entry includes that caller
  context without putting it in the window URL.
- Use **Complete** when the follow-up is finished. Completed notes can be
  reopened, edited, or explicitly deleted.
- Use the pin button in the Notes title bar to keep that window above other
  windows for the current Notes session.
- Use the question-mark button beside Pin for an in-app guide to creating,
  scheduling, finding, completing, and safely closing notes.

The Notes window supports Open, Completed, and All filters, local search, and
groups incomplete notes as Overdue, Today, Upcoming, or No reminder.

Unsaved editor text lives only in the open Notes window. Closing that window
through its title bar, the taskbar, or `Alt+F4` asks before discarding a changed
draft. Exiting Calltrix ends the Notes window, so save an important draft before
closing the whole application.

## Reminder Behavior

The yellow circle on the main Notes icon shows the number of incomplete
reminders that are due. It remains until the corresponding notes are completed,
rescheduled, or deleted.

While Calltrix is running, its Rust scheduler checks reminder times even if the
Notes window is closed or the main window is minimized. If Calltrix was closed
when a reminder became due, it reconciles overdue reminders on the next launch.

System notifications are best effort and follow the existing notification
setting and operating-system permission. They deliberately use generic text and
never include the note, caller name, phone number, SIP address, account, or
identifier. Disabling or suppressing system notifications does not remove the
yellow in-app indicator.

Calltrix does not currently run a Windows background service or OS task solely
for reminders. Therefore it does not promise an exact system notification while
the application is closed.

## Time And Timezone

The editor uses the computer's current local timezone. Calltrix stores the
selected instant in UTC and converts it back to the current local timezone for
display. Changing the computer timezone changes the displayed local time but
not the saved instant.

## Storage And Privacy

Notes are stored locally in `calltrix.db` under the Tauri-managed application
data directory. They use the same unencrypted local SQLite storage boundary as
contacts, history, and messages.

Notes have independent retention:

- completing a note does not delete it;
- clearing call history, deleting a contact, or deleting an account does not
  silently delete the note;
- removing a note requires an explicit confirmation in the UI.

The initial local quota is 500 notes and 8 MiB of combined note text. When the
quota is reached, delete notes that are no longer needed before creating
another one.

Removing a note deletes its active database record, but it is not secure
erasure. Older copies may remain in SQLite free pages, filesystem backups, or a
retained database-corruption backup. Calltrix does not log note content and
does not place it in notification or event payloads.

The persistence, permission, lifecycle, and rollback decision is recorded in
`docs/adr/0002-operator-notes-and-reminders.md`.
