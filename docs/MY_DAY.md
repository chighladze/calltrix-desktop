# My Day

Open the chart beside **History** in the main window. Choose **Today**,
**Yesterday**, **7 days** or **30 days**. The last two include today.
Each day starts at midnight in the computer's local time zone. The view
rolls forward at the next midnight.

**All accounts** covers this local Calltrix profile, including older calls
and reminders without an account. Selecting a SIP account filters the view
without changing the account used for dialing. Anyone with access to the
profile can select all accounts. The figures cover activity observed on
this device only.

## Reading the overview

- **SIP online time** adds up observed registration intervals. Expand the
  session count to see the start, end and duration of each interval.
  A registered phone can still be on hold or in Do Not Disturb. This timer
  does not measure time available in a call queue.
- **Calls by hour** counts all recorded calls by the local hour they started.
  For several days, each bar combines that hour across the selected days.
  Expand the chart heading for exact counts.
- **Manual answers within 10s** counts connections within 10 seconds of a
  locally observed incoming call, including exactly 10 seconds. The percentage
  and median use only manual answers with a usable timing measurement. The
  time includes local call setup. A dash means there is no measurement.

## Comparing calls

**Calls** compares the selection with the preceding full period of the same
number of calendar days. **So far** includes the part of today that has elapsed.
Calls appear after History saves them. A call spanning midnight belongs to
the day it started.

| Metric | How Calltrix counts it |
| --- | --- |
| Answer rate | Answered inbound calls divided by answered, missed and declined inbound calls combined. |
| Answer source | Manual includes the main window, incoming window and hotkey. Automatic reflects stored reports only. The Windows alpha keeps unattended answering disabled. Older calls may have an unknown source. |
| Outbound success | Connected outbound calls divided by outbound attempts. A connection timestamp or a positive recorded duration establishes a connection. Old sub-second calls without a report can be undercounted. |
| Talk time | Recorded seconds after connection, including hold. The average divides by answered inbound and connected outbound calls. Longest call uses the largest connected duration. |

**Reminders** shows the current completion status of reminders due within
the selection. **Open Notes** opens the existing [Notes window](OPERATOR_NOTES.md).
Only reminders linked to the selected account appear when filtering.

## Local data and limits

Deleting a call removes it from the statistics. Clearing history leaves
notes and registration sessions intact. Session tracking starts with this
version. Calltrix stores session times and the account ID locally and prunes
intervals ending more than 32 days ago at startup, on checkpoint writes and
daily while idle. My Day sends no data to a server.

The timer checkpoints every 30 seconds. A crash can lose time since the last
successful checkpoint. Gaps longer than 90 seconds and backward clock changes
split sessions. Overlapping time counts once. A brief disconnect between two
observations can go unnoticed.
