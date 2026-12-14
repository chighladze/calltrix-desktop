//! Single-owner scheduler for persisted operator reminders.

use std::{future::Future, sync::Arc, time::Duration};

use jiff::Timestamp;
use parking_lot::Mutex;
use tauri::{async_runtime::JoinHandle, AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
use tokio::{
    sync::{watch, Notify},
    time::Instant,
};

use crate::{
    commands::operator_notes::utc_now_string,
    db::{Database, OperatorReminderScan},
    models::OperatorReminderDueEvent,
    settings::SettingsManager,
};

const MAX_SCAN_DELAY: Duration = Duration::from_secs(60);
const MIN_SCAN_DELAY: Duration = Duration::from_millis(100);

pub(crate) struct ReminderRuntime {
    wake: Arc<Notify>,
    cancel: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl ReminderRuntime {
    pub(crate) fn start(
        app: AppHandle,
        db: Arc<Database>,
        settings: Arc<SettingsManager>,
    ) -> Arc<Self> {
        let wake = Arc::new(Notify::new());
        let (cancel, cancel_rx) = watch::channel(false);
        let wake_for_task = Arc::clone(&wake);
        let task = tauri::async_runtime::spawn(run_reminder_loop(
            app,
            db,
            settings,
            wake_for_task,
            cancel_rx,
        ));
        Arc::new(Self {
            wake,
            cancel,
            task: Mutex::new(Some(task)),
        })
    }

    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }

    /// Requests cancellation and transfers join ownership to a bounded helper
    /// task. The main-window shutdown path then continues its existing SIP
    /// grace period, giving this join a chance to finish without blocking a
    /// Tauri window callback on an async runtime.
    pub(crate) fn shutdown(&self) {
        signal_scheduler_shutdown(&self.cancel, &self.wake);
        if let Some(task) = self.task.lock().take() {
            tauri::async_runtime::spawn(async move {
                let mut task = task;
                if tokio::time::timeout(Duration::from_secs(2), &mut task)
                    .await
                    .is_err()
                {
                    tracing::warn!("[REMINDERS] Scheduler shutdown timed out");
                    task.abort();
                    let _ = task.await;
                }
            });
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReminderScanFailure {
    Database,
    Task,
}

async fn run_reminder_loop(
    app: AppHandle,
    db: Arc<Database>,
    settings: Arc<SettingsManager>,
    wake: Arc<Notify>,
    cancel: watch::Receiver<bool>,
) {
    let scan_db = Arc::clone(&db);
    run_scheduler_loop(
        wake,
        cancel,
        move || {
            let scan_db = Arc::clone(&scan_db);
            async move {
                let now_utc = utc_now_string();
                match tokio::task::spawn_blocking(move || {
                    scan_db.claim_due_operator_reminders(&now_utc)
                })
                .await
                {
                    Ok(Ok(scan)) => Ok(scan),
                    Ok(Err(_)) => Err(ReminderScanFailure::Database),
                    Err(_) => Err(ReminderScanFailure::Task),
                }
            }
        },
        move |scan| publish_due_reminders(&app, &db, &settings, scan),
    )
    .await;
}

async fn run_scheduler_loop<Scan, ScanFuture, Publish>(
    wake: Arc<Notify>,
    mut cancel: watch::Receiver<bool>,
    mut scan: Scan,
    mut publish: Publish,
) where
    Scan: FnMut() -> ScanFuture,
    ScanFuture: Future<Output = Result<OperatorReminderScan, ReminderScanFailure>>,
    Publish: FnMut(&OperatorReminderScan),
{
    loop {
        if *cancel.borrow() {
            break;
        }

        let delay = match scan().await {
            Ok(scan) => {
                publish(&scan);
                delay_until_next_scan(scan.next_due_at_utc.as_deref())
            }
            Err(ReminderScanFailure::Database) => {
                tracing::warn!("[REMINDERS] Reminder scan failed");
                MAX_SCAN_DELAY
            }
            Err(ReminderScanFailure::Task) => {
                tracing::warn!("[REMINDERS] Reminder scan task failed");
                MAX_SCAN_DELAY
            }
        };

        tokio::select! {
            changed = cancel.changed() => {
                if changed.is_err() || *cancel.borrow() {
                    break;
                }
            }
            _ = wake.notified() => {}
            _ = tokio::time::sleep_until(Instant::now() + delay) => {}
        }
    }
}

fn signal_scheduler_shutdown(cancel: &watch::Sender<bool>, wake: &Notify) {
    let _ = cancel.send(true);
    wake.notify_waiters();
}

fn publish_due_reminders(
    app: &AppHandle,
    db: &Database,
    settings: &SettingsManager,
    scan: &OperatorReminderScan,
) {
    if scan.claimed_count == 0 {
        return;
    }

    let due_event = OperatorReminderDueEvent {
        count: scan.claimed_count,
    };
    let _ = app.emit_to("main", "operator-reminders-due", &due_event);
    let _ = app.emit_to("notes", "operator-reminders-due", &due_event);

    if let Ok(summary) = db.get_operator_note_summary(&utc_now_string()) {
        let _ = app.emit_to("main", "operator-notes-changed", &summary);
        let _ = app.emit_to("notes", "operator-notes-changed", &summary);
    }

    if settings.get_settings().enable_notifications
        && app
            .notification()
            .builder()
            .title("Calltrix reminder")
            .body("Open Calltrix to review your notes.")
            .show()
            .is_err()
    {
        tracing::warn!("[REMINDERS] OS notification delivery failed");
    }
}

fn delay_until_next_scan(next_due_at_utc: Option<&str>) -> Duration {
    let Some(next_due_at_utc) = next_due_at_utc else {
        return MAX_SCAN_DELAY;
    };
    let Some(next_due) = crate::timestamps::parse(next_due_at_utc) else {
        return MAX_SCAN_DELAY;
    };
    let until_due = next_due.duration_since(Timestamp::now());
    match Duration::try_from(until_due) {
        Ok(delay) => delay.clamp(MIN_SCAN_DELAY, MAX_SCAN_DELAY),
        Err(_) => MIN_SCAN_DELAY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn scheduler_delay_is_short_and_capped() {
        assert_eq!(delay_until_next_scan(None), MAX_SCAN_DELAY);
        assert_eq!(
            delay_until_next_scan(Some("not-a-timestamp")),
            MAX_SCAN_DELAY
        );

        let far_future = format!("{:.3}", Timestamp::now() + Duration::from_secs(7200));
        assert_eq!(delay_until_next_scan(Some(&far_future)), MAX_SCAN_DELAY);

        let overdue = format!("{:.3}", Timestamp::now() - Duration::from_secs(1));
        assert_eq!(delay_until_next_scan(Some(&overdue)), MIN_SCAN_DELAY);
    }

    #[tokio::test]
    async fn scheduler_reconciles_persisted_due_items_on_startup() {
        let wake = Arc::new(Notify::new());
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let scan_count = Arc::new(AtomicUsize::new(0));
        let published_count = Arc::new(AtomicUsize::new(0));

        let scans = Arc::clone(&scan_count);
        let published = Arc::clone(&published_count);
        run_scheduler_loop(
            wake,
            cancel_rx,
            move || {
                scans.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Ok(OperatorReminderScan {
                    claimed_count: 2,
                    next_due_at_utc: None,
                }))
            },
            move |scan| {
                published.fetch_add(scan.claimed_count as usize, Ordering::SeqCst);
                let _ = cancel_tx.send(true);
            },
        )
        .await;

        assert_eq!(scan_count.load(Ordering::SeqCst), 1);
        assert_eq!(published_count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn repeated_wakes_are_coalesced_without_losing_the_rescan() {
        let wake = Arc::new(Notify::new());
        for _ in 0..16 {
            wake.notify_one();
        }
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let scan_count = Arc::new(AtomicUsize::new(0));
        let scans = Arc::clone(&scan_count);

        run_scheduler_loop(
            wake,
            cancel_rx,
            move || {
                let current = scans.fetch_add(1, Ordering::SeqCst) + 1;
                if current == 2 {
                    let _ = cancel_tx.send(true);
                }
                std::future::ready(Ok(OperatorReminderScan {
                    claimed_count: 0,
                    next_due_at_utc: None,
                }))
            },
            |_| {},
        )
        .await;

        assert_eq!(scan_count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn preexisting_cancellation_skips_scan_and_publish() {
        let wake = Arc::new(Notify::new());
        let (cancel_tx, cancel_rx) = watch::channel(true);
        let scan_count = Arc::new(AtomicUsize::new(0));
        let publish_count = Arc::new(AtomicUsize::new(0));
        let scans = Arc::clone(&scan_count);
        let published = Arc::clone(&publish_count);

        run_scheduler_loop(
            wake,
            cancel_rx,
            move || {
                scans.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Ok(OperatorReminderScan {
                    claimed_count: 1,
                    next_due_at_utc: None,
                }))
            },
            move |_| {
                published.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;

        assert!(*cancel_tx.borrow());
        assert_eq!(scan_count.load(Ordering::SeqCst), 0);
        assert_eq!(publish_count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn shutdown_signal_is_idempotent_and_wakes_waiters() {
        let wake = Arc::new(Notify::new());
        let waiter_wake = Arc::clone(&wake);
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let waiter = tokio::spawn(async move {
            let notified = waiter_wake.notified();
            let _ = ready_tx.send(());
            notified.await;
        });
        let (cancel_tx, cancel_rx) = watch::channel(false);

        ready_rx.await.expect("waiter ready");
        signal_scheduler_shutdown(&cancel_tx, &wake);
        signal_scheduler_shutdown(&cancel_tx, &wake);

        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("shutdown should wake scheduler")
            .expect("waiter task");
        assert!(*cancel_rx.borrow());
    }
}
