//! Local calendar windows and confirmed registration intervals. Calls and answer
//! timing already travel together through the durable history writer.
use crate::{
    db::Database,
    error::{AppError, AppResult},
    models::{MyDayQuery, MyDayRange, MyDaySummary},
    sip::SipEngine,
};
use jiff::{
    civil::Date,
    tz::{AmbiguousOffset, Offset},
    SignedDuration, Span, Timestamp, Zoned,
};
use parking_lot::Mutex;
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;
use uuid::Uuid;

const CHECKPOINT_SECS: u64 = 30;
const MAX_GAP_MS: i64 = 90_000;
const MAX_PENDING: usize = 512;

pub(crate) fn retention_cutoff(now_ms: i64) -> i64 {
    now_ms.saturating_sub(32 * 86_400_000)
}

pub(crate) struct Period {
    pub previous_start_ms: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub as_of_ms: i64,
    pub refresh_at_ms: i64,
}

impl Period {
    fn at(range: MyDayRange, now: &Zoned) -> AppResult<Self> {
        let invalid = || AppError::InvalidArgument("Invalid local calendar date".into());
        let today = now.date();
        let tomorrow = today.tomorrow().map_err(|_| invalid())?;
        let days = Span::new().days(match range {
            MyDayRange::Today | MyDayRange::Yesterday => 1,
            MyDayRange::Last7 => 7,
            MyDayRange::Last30 => 30,
        });
        let end = if range == MyDayRange::Yesterday {
            today
        } else {
            tomorrow
        };
        let start = end.checked_sub(days).map_err(|_| invalid())?;
        let previous = start.checked_sub(days).map_err(|_| invalid())?;
        // Resolve each date independently. Some zones repeat or skip midnight.
        let zone = now.time_zone();
        let boundary = |date: Date| {
            let midnight = date.at(0, 0, 0, 0);
            (0..=1440)
                .find_map(|minute| {
                    let time = midnight
                        .checked_add(SignedDuration::from_secs(minute * 60))
                        .ok()?;
                    let instant = zone.to_ambiguous_timestamp(time);
                    if matches!(instant.offset(), AmbiguousOffset::Gap { .. }) {
                        return None;
                    }
                    instant.earlier().ok()
                })
                .map(Timestamp::as_millisecond)
                .ok_or_else(invalid)
        };
        Ok(Self {
            previous_start_ms: boundary(previous)?,
            start_ms: boundary(start)?,
            end_ms: boundary(end)?,
            as_of_ms: now.timestamp().as_millisecond(),
            refresh_at_ms: boundary(tomorrow)?,
        })
    }
}

#[derive(Clone)]
pub(crate) struct RegistrationInterval {
    pub id: String,
    pub account_id: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Default)]
struct Activity {
    live: Option<RegistrationInterval>,
    pending: Vec<RegistrationInterval>,
    stopped: bool,
}

impl Activity {
    /// Returns true when the renderer needs a new snapshot. A refresh of the
    /// same binding only advances its checkpoint. Never invent time during sleep.
    fn sample(&mut self, account: Option<String>, now: i64) -> bool {
        if self.stopped {
            return false;
        }
        let was_live = self.live.is_some();
        if let Some(mut row) = self.live.take() {
            if (0..=MAX_GAP_MS).contains(&(now - row.end_ms)) {
                row.end_ms = now;
                if account.as_ref() == Some(&row.account_id) {
                    self.live = Some(row);
                    return false;
                }
            }
            if self.pending.len() < MAX_PENDING {
                self.pending.push(row);
            } else {
                tracing::warn!("[MY DAY] Registration checkpoint queue full");
            }
        }
        self.live = account.map(|account_id| RegistrationInterval {
            id: Uuid::new_v4().to_string(),
            account_id,
            start_ms: now,
            end_ms: now,
        });
        was_live || self.live.is_some()
    }
}

#[derive(Default)]
pub(crate) struct MyDayTracker {
    activity: Mutex<Activity>,
    last_prune_date: Mutex<Option<Date>>,
    pub(crate) query_gate: tokio::sync::Mutex<()>,
    changed: Notify,
}

impl MyDayTracker {
    pub(crate) fn start(
        db: Arc<Database>,
        sip: Arc<SipEngine>,
        invalidate: impl Fn() + Send + 'static,
    ) -> Arc<Self> {
        let tracker = Arc::new(Self::default());
        let worker = tracker.clone();
        tauri::async_runtime::spawn(async move {
            let mut timer = tokio::time::interval(Duration::from_secs(CHECKPOINT_SECS));
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let changed = tokio::select! {
                    _ = worker.changed.notified() => true,
                    _ = timer.tick() => worker.sample(&sip),
                };
                if worker.activity.lock().stopped {
                    break;
                }
                if changed {
                    // Also fires when a checkpoint repairs a missed SIP event.
                    invalidate();
                }
                let (writer, db) = (worker.clone(), db.clone());
                let result = tauri::async_runtime::spawn_blocking(move || writer.flush(&db)).await;
                if !matches!(result, Ok(Ok(_))) {
                    tracing::warn!("[MY DAY] Registration checkpoint unavailable");
                }
            }
        });
        tracker
    }

    fn sample(&self, sip: &SipEngine) -> bool {
        let mut state = self.activity.lock();
        state.sample(
            sip.registered_account_id(),
            Timestamp::now().as_millisecond(),
        )
    }

    pub(crate) fn observe(&self, sip: &SipEngine) {
        if self.sample(sip) {
            self.changed.notify_one();
        }
    }

    // Only the writer drains the queue. No storage access under the event lock.
    fn flush(&self, db: &Database) -> AppResult<Option<String>> {
        self.flush_at(db, Timestamp::now())
    }

    fn flush_at(&self, db: &Database, now: Timestamp) -> AppResult<Option<String>> {
        let mut last_prune = self.last_prune_date.lock();
        let (mut rows, live) = {
            let state = self.activity.lock();
            (state.pending.clone(), state.live.clone())
        };
        let pending = rows.len();
        let active_id = live.as_ref().map(|row| row.id.clone());
        rows.extend(live);
        // Also expire stale sessions if the app stays open and offline for days.
        let today = Offset::UTC.to_datetime(now).date();
        if !rows.is_empty() || *last_prune != Some(today) {
            db.save_my_day_sessions(&rows, retention_cutoff(now.as_millisecond()))?;
            *last_prune = Some(today);
            self.activity.lock().pending.drain(..pending);
        }
        Ok(active_id)
    }

    pub(crate) fn summary(
        &self,
        db: &Database,
        sip: &SipEngine,
        query: MyDayQuery,
    ) -> AppResult<MyDaySummary> {
        self.observe(sip);
        let active_id = self.flush(db)?;
        let period = Period::at(query.range, &Zoned::now())?;
        db.my_day_summary(query.account_id.as_deref(), &period, active_id.as_deref())
    }

    pub(crate) fn shutdown(&self, db: &Database) {
        {
            let mut state = self.activity.lock();
            state.sample(None, Timestamp::now().as_millisecond());
            state.stopped = true;
        }
        self.changed.notify_one();
        if self.flush(db).is_err() {
            tracing::warn!("[MY DAY] Final registration checkpoint unavailable");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::tz::TimeZone;

    #[test]
    fn local_calendar_includes_today_and_refreshes_yesterday_at_next_midnight() {
        let ms = |date| crate::timestamps::parse(date).unwrap().as_millisecond();
        let now = crate::timestamps::parse("2024-03-01T00:00:00+05:30")
            .unwrap()
            .to_zoned(TimeZone::fixed(Offset::from_seconds(19_800).unwrap()));
        let today = Period::at(MyDayRange::Today, &now).unwrap();
        let yesterday = Period::at(MyDayRange::Yesterday, &now).unwrap();
        assert_eq!(today.start_ms, now.timestamp().as_millisecond());
        assert_eq!(yesterday.start_ms, ms("2024-02-29T00:00:00+05:30"));
        assert_eq!(yesterday.end_ms, today.start_ms);
        assert_eq!(yesterday.refresh_at_ms, today.end_ms);
        let week = Period::at(MyDayRange::Last7, &now).unwrap();
        assert_eq!(week.start_ms, ms("2024-02-24T00:00:00+05:30"));
        assert_eq!(week.previous_start_ms, ms("2024-02-17T00:00:00+05:30"));
        let month = Period::at(MyDayRange::Last30, &now).unwrap();
        assert_eq!(month.start_ms, ms("2024-02-01T00:00:00+05:30"));
        assert_eq!(month.previous_start_ms, ms("2024-01-02T00:00:00+05:30"));
    }

    #[test]
    fn local_days_follow_skipped_and_repeated_midnight() {
        // This synthetic zone jumps from 00:00 to 01:00 in March and
        // repeats 00:00 in November. It needs no host time-zone database.
        let zone = TimeZone::posix("EST5EDT,M3.2.0/0,M11.1.0/1").unwrap();
        for (date, start, hours) in [
            ("2024-03-10T12:00:00Z", "2024-03-10T05:00:00Z", 23),
            ("2024-11-03T12:00:00Z", "2024-11-03T04:00:00Z", 25),
        ] {
            let now = crate::timestamps::parse(date)
                .unwrap()
                .to_zoned(zone.clone());
            let today = Period::at(MyDayRange::Today, &now).unwrap();
            let yesterday = Period::at(MyDayRange::Yesterday, &now).unwrap();
            assert_eq!(
                today.start_ms,
                crate::timestamps::parse(start).unwrap().as_millisecond()
            );
            assert_eq!(today.end_ms - today.start_ms, hours * 3_600_000);
            assert_eq!(yesterday.end_ms, today.start_ms);
            assert_eq!(yesterday.refresh_at_ms, today.end_ms);
        }
    }

    #[test]
    fn refresh_switch_offline_reconnect_and_stop_do_not_duplicate_intervals() {
        let mut state = Activity::default();
        assert!(!state.sample(None, 1));
        assert!(state.sample(Some("a".into()), 10));
        assert!(!state.sample(Some("a".into()), 50));
        assert!(state.sample(Some("b".into()), 100));
        assert!(state.sample(None, 120));
        assert!(!state.sample(None, 121));
        assert!(state.sample(Some("b".into()), 140));
        assert!(state.sample(None, 160));
        state.stopped = true;
        assert!(!state.sample(Some("b".into()), 180));
        assert!(state.live.is_none());
        let spans: Vec<_> = state
            .pending
            .iter()
            .map(|r| (r.account_id.as_str(), r.start_ms, r.end_ms))
            .collect();
        assert_eq!(spans, [("a", 10, 100), ("b", 100, 120), ("b", 140, 160)]);
        assert_ne!(state.pending[1].id, state.pending[2].id);
    }

    #[test]
    fn offline_checkpoint_expires_old_sessions_without_an_app_restart() {
        let db = Database::open(&":memory:".into()).unwrap();
        let now = crate::timestamps::parse("2030-01-01T12:00:00Z").unwrap();
        let day = Period::at(MyDayRange::Today, &now.to_zoned(TimeZone::UTC)).unwrap();
        let tracker = MyDayTracker::default();
        {
            let mut state = tracker.activity.lock();
            state.sample(Some("a".into()), day.as_of_ms - 1_000);
            state.sample(None, day.as_of_ms);
        }
        tracker.flush_at(&db, now).unwrap();
        assert_eq!(
            db.my_day_summary(None, &day, None).unwrap().sessions.len(),
            1
        );
        tracker
            .flush_at(&db, now + Duration::from_secs(33 * 86_400))
            .unwrap();
        assert!(db
            .my_day_summary(None, &day, None)
            .unwrap()
            .sessions
            .is_empty());
    }

    #[test]
    fn sleep_and_clock_rollback_close_at_last_observation() {
        let mut state = Activity::default();
        for t in [0, 30_000, 120_001, 130_000, 110_000] {
            state.sample(Some("a".into()), t);
        }
        assert_eq!(state.pending[0].end_ms, 30_000);
        assert_eq!(state.pending[1].start_ms, 120_001);
        assert_eq!(state.pending[1].end_ms, 130_000);
        assert_eq!(state.live.unwrap().start_ms, 110_000);
    }
}
