//! Bounded local history writes. Durable staging precedes the worker queue.
use crate::{
    db::Database,
    models::{CallEndEvidence, CallRecord, CompletedCallReport},
};
use parking_lot::Mutex;
use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, Notify};

const CAPACITY: usize = 64;
const ATTEMPTS: usize = 3;
const RECOVERY_INTERVAL: Duration = Duration::from_secs(5);
const REPLAY_BATCH: usize = 16;

pub(crate) type HistoryJob = (u32, Box<crate::sip::CompletedCallHistory>);

#[derive(Debug)]
pub(crate) struct HistoryHandoff {
    ended: Instant,
    staged: AtomicBool,
}

impl HistoryHandoff {
    pub(crate) fn new(ended: Instant) -> Self {
        Self {
            ended,
            staged: AtomicBool::new(false),
        }
    }

    pub(crate) fn is_staged(&self) -> bool {
        self.staged.load(Ordering::Acquire)
    }
}

fn retry<T, E>(
    mut operation: impl FnMut() -> Result<T, E>,
    mut wait: impl FnMut(Duration),
) -> Result<T, E> {
    for attempt in 0..ATTEMPTS {
        match operation() {
            Ok(value) => return Ok(value),
            Err(error) if attempt + 1 == ATTEMPTS => return Err(error),
            Err(_) => wait(Duration::from_millis(100 * (attempt as u64 + 1))),
        }
    }
    unreachable!()
}

pub(crate) struct HistoryWriter {
    db: Arc<Database>,
    launch_id: uuid::Uuid,
    sender: mpsc::Sender<String>,
    pending: Arc<Mutex<HashSet<String>>>,
    stopping: Arc<AtomicBool>,
    wake: Arc<Notify>,
    intake_wake: Notify,
    intake_drained: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    replay_needed: Arc<AtomicBool>,
    last_clear: tokio::sync::Mutex<Option<Instant>>,
}

impl HistoryWriter {
    pub(crate) fn start(
        db: Arc<Database>,
        launch_id: uuid::Uuid,
        completed: impl Fn() + Send + Sync + 'static,
    ) -> Arc<Self> {
        let (sender, mut receiver) = mpsc::channel::<String>(CAPACITY);
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let stopping = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(Notify::new());
        // Startup may have left staged rows when a temporary error prevented replay.
        let replay_needed = Arc::new(AtomicBool::new(true));
        let writer = Arc::new(Self {
            db: db.clone(),
            launch_id,
            sender,
            pending: pending.clone(),
            stopping: stopping.clone(),
            wake: wake.clone(),
            intake_wake: Notify::new(),
            intake_drained: Mutex::new(None),
            replay_needed: replay_needed.clone(),
            last_clear: tokio::sync::Mutex::new(None),
        });
        tauri::async_runtime::spawn(async move {
            let mut recovery = tokio::time::interval_at(
                tokio::time::Instant::now() + RECOVERY_INTERVAL,
                RECOVERY_INTERVAL,
            );
            recovery.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let next = tokio::select! {
                    _ = wake.notified() => break,
                    job = receiver.recv() => job,
                    _ = recovery.tick() => {
                        if replay_needed.swap(false, Ordering::AcqRel) {
                            let db = db.clone();
                            let recovered = tauri::async_runtime::spawn_blocking(move || db.replay_pending_history_batch(REPLAY_BATCH)).await;
                            match recovered {
                                Ok(Ok((count, batch_was_full))) => {
                                    if count != 0 { completed(); }
                                    if batch_was_full { replay_needed.store(true, Ordering::Release); }
                                }
                                _ => replay_needed.store(true, Ordering::Release),
                            }
                        }
                        continue;
                    }
                };
                let Some(id) = next else { break };
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                let commit_db = db.clone();
                let commit_id = id.clone();
                let result = tauri::async_runtime::spawn_blocking(move || {
                    retry(
                        || commit_db.commit_pending_history(&commit_id),
                        std::thread::sleep,
                    )
                })
                .await;
                let committed = matches!(result, Ok(Ok(true)));
                if result.is_err() || matches!(result, Ok(Err(_))) {
                    replay_needed.store(true, Ordering::Release);
                    tracing::warn!("[HISTORY] Commit failed; pending history retained for retry");
                }
                if committed {
                    completed();
                }
                pending.lock().remove(&id);
            }
        });
        writer
    }

    /// The SIP event bridge only enqueues. Blocking storage, fingerprinting and
    /// retries must never delay incoming calls, registration events or MESSAGE.
    pub(crate) fn start_intake(
        self: &Arc<Self>,
        next_retry: impl Fn(u32) -> Option<HistoryJob> + Send + 'static,
        did_stage: impl Fn(u32) + Send + 'static,
    ) -> mpsc::Sender<HistoryJob> {
        let (sender, mut receiver) = mpsc::channel::<HistoryJob>(CAPACITY);
        let (drained, finished) = std::sync::mpsc::channel();
        *self.intake_drained.lock() = Some(finished);
        let writer = self.clone();
        tauri::async_runtime::spawn(async move {
            let mut recovery = tokio::time::interval_at(
                tokio::time::Instant::now() + RECOVERY_INTERVAL,
                RECOVERY_INTERVAL,
            );
            recovery.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut last_retry = 0;
            loop {
                let next = tokio::select! {
                    job = receiver.recv() => job,
                    _ = writer.intake_wake.notified() => {
                        receiver.close();
                        continue;
                    }
                    _ = recovery.tick(), if !writer.stopping.load(Ordering::Acquire) => {
                        let Some(job) = next_retry(last_retry) else { continue; };
                        last_retry = job.0;
                        Some(job)
                    }
                };
                let Some((id, history)) = next else { break };
                let (record, evidence, handoff) = *history;
                if writer.submit(record, Some(evidence), &handoff).await {
                    did_stage(id);
                }
            }
            // The SIP bridge may still be delivering terminal events created
            // by shutdown. Stage all remaining engine handoffs once in ID order.
            if writer.stopping.load(Ordering::Acquire) {
                let mut cursor = 0;
                while let Some((id, history)) = next_retry(cursor) {
                    if id <= cursor {
                        break;
                    }
                    cursor = id;
                    let (record, evidence, handoff) = *history;
                    if writer.submit(record, Some(evidence), &handoff).await {
                        did_stage(id);
                    }
                }
            }
            let _ = drained.send(());
        });
        sender
    }

    async fn submit(
        &self,
        record: CallRecord,
        evidence: Option<CallEndEvidence>,
        handoff: &HistoryHandoff,
    ) -> bool {
        let id = record.id.clone();
        let launch_id = self.launch_id;
        self.stage_and_enqueue(id, handoff, move |db| {
            let report = evidence.and_then(|evidence| {
                CompletedCallReport::from_terminal_call(
                    &record,
                    evidence,
                    launch_id,
                    crate::runtime_diagnostics::binary_build_id(),
                )
            });
            retry(
                || db.stage_call_history(&record, report.as_ref()),
                std::thread::sleep,
            )
        })
        .await
    }

    async fn stage_and_enqueue(
        &self,
        id: String,
        handoff: &HistoryHandoff,
        stage: impl FnOnce(Arc<Database>) -> crate::error::AppResult<()> + Send + 'static,
    ) -> bool {
        // Clear/delete share this gate through every retry and enqueue. A row
        // submitted before deletion cannot appear after a successful deletion.
        let last_clear = self.last_clear.lock().await;
        // Queued copies of the same terminal event share this marker even
        // after engine eviction or user deletion of the committed row.
        if handoff.is_staged() || last_clear.is_some_and(|cutoff| handoff.ended <= cutoff) {
            handoff.staged.store(true, Ordering::Release);
            return true;
        }
        if !self.pending.lock().insert(id.clone()) {
            return true;
        }
        let db = self.db.clone();
        let staged = tauri::async_runtime::spawn_blocking(move || stage(db)).await;
        if !matches!(staged, Ok(Ok(()))) {
            self.pending.lock().remove(&id);
            tracing::warn!("[HISTORY] Durable handoff failed; call history was not saved");
            return false;
        }
        handoff.staged.store(true, Ordering::Release);
        if self.stopping.load(Ordering::Acquire) || self.sender.try_send(id.clone()).is_err() {
            self.pending.lock().remove(&id);
            self.replay_needed.store(true, Ordering::Release);
            tracing::warn!("[HISTORY] Pending history retained for replay");
        }
        true
    }

    pub(crate) async fn clear(&self) -> Result<(), String> {
        let mut last_clear = self.last_clear.lock().await;
        let cutoff = Instant::now();
        let db = self.db.clone();
        tauri::async_runtime::spawn_blocking(move || db.clear_call_history())
            .await
            .map_err(|_| "History worker unavailable".to_string())?
            .map_err(|_| "Call history could not be cleared".to_string())?;
        *last_clear = Some(cutoff);
        Ok(())
    }

    pub(crate) async fn delete(&self, id: String) -> Result<(), String> {
        let _staging = self.last_clear.lock().await;
        let db = self.db.clone();
        tauri::async_runtime::spawn_blocking(move || db.delete_call_record(&id))
            .await
            .map_err(|_| "History worker unavailable".to_string())?
            .map_err(|_| "Call history entry could not be deleted".to_string())
    }

    pub(crate) fn shutdown(&self) {
        self.stopping.store(true, Ordering::Release);
        self.wake.notify_one();
        self.intake_wake.notify_one();
    }

    /// Called from the synchronous native exit handler after hanging up calls.
    /// Staging is enough for restart replay; a broken disk must not hang exit.
    pub(crate) fn wait_for_shutdown_staging(&self) {
        if let Some(finished) = self.intake_drained.lock().take() {
            if finished.recv_timeout(Duration::from_secs(3)).is_err() {
                tracing::warn!("[HISTORY] Exit deadline reached while staging completed calls");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn clear_fences_failed_or_delayed_terminal_events_but_keeps_new_calls() {
        let path = std::env::temp_dir().join(format!(
            "calltrix-history-clear-{}.db",
            uuid::Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(&path).unwrap());
        let writer = HistoryWriter::start(db.clone(), uuid::Uuid::new_v4(), || {});
        let record: CallRecord =
            serde_json::from_str(include_str!("../../tests/contract/call_record.json")).unwrap();
        let before = HistoryHandoff::new(Instant::now());
        assert!(
            !writer
                .stage_and_enqueue(record.id.clone(), &before, |_| Err(
                    crate::error::AppError::General("synthetic failure".into())
                ))
                .await
        );
        assert!(!before.is_staged());
        writer.clear().await.unwrap();
        assert!(writer.submit(record.clone(), None, &before).await);
        assert!(before.is_staged());
        assert!(db.get_call_history(None).unwrap().is_empty());
        assert_eq!(db.replay_pending_history().unwrap(), 0);
        writer.shutdown();
        let after = HistoryHandoff::new(Instant::now() + Duration::from_millis(1));
        assert!(writer.submit(record, None, &after).await);
        assert_eq!(db.replay_pending_history().unwrap(), 1);
        drop(writer);
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn a_blocked_history_write_leaves_the_sip_event_sender_free() {
        let path =
            std::env::temp_dir().join(format!("calltrix-intake-{}.db", uuid::Uuid::new_v4()));
        let db = Arc::new(Database::open(&path).unwrap());
        let (committed, mut notification) = mpsc::unbounded_channel();
        let writer = HistoryWriter::start(db.clone(), uuid::Uuid::new_v4(), move || {
            let _ = committed.send(());
        });
        let input = writer.start_intake(|_| None, |_| {});
        let lock = writer.last_clear.lock().await;
        let report: CompletedCallReport = serde_json::from_str(include_str!(
            "../../tests/contract/completed_call_report.json"
        ))
        .unwrap();
        let mut record: CallRecord =
            serde_json::from_str(include_str!("../../tests/contract/call_record.json")).unwrap();
        record.id = report.report_id.to_string();
        let marker = Arc::new(HistoryHandoff::new(Instant::now()));
        input
            .try_send((7, Box::new((record, report.evidence, marker.clone()))))
            .unwrap();
        tokio::task::yield_now().await;
        assert!(!marker.is_staged());
        assert!(notification.try_recv().is_err());
        drop(lock);
        tokio::time::timeout(Duration::from_secs(15), notification.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(marker.is_staged());
        assert!(db
            .completed_call_report(&report.report_id.to_string())
            .unwrap()
            .is_some());
        writer.shutdown();
        drop(input);
        drop(writer);
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn shutdown_stages_a_terminal_call_even_when_its_notification_was_missed() {
        let path = std::env::temp_dir().join(format!(
            "calltrix-shutdown-report-{}.db",
            uuid::Uuid::new_v4()
        ));
        let db = Arc::new(Database::open(&path).unwrap());
        let report: CompletedCallReport = serde_json::from_str(include_str!(
            "../../tests/contract/completed_call_report.json"
        ))
        .unwrap();
        let mut record: CallRecord =
            serde_json::from_str(include_str!("../../tests/contract/call_record.json")).unwrap();
        record.id = report.report_id.to_string();
        let handoff = Arc::new(HistoryHandoff::new(Instant::now()));
        let writer = HistoryWriter::start(db.clone(), report.launch_id, || {});
        let pending = handoff.clone();
        let _sender = writer.start_intake(
            move |_| {
                (!pending.is_staged()).then(|| {
                    (
                        7,
                        Box::new((record.clone(), report.evidence.clone(), pending.clone())),
                    )
                })
            },
            |_| {},
        );
        tauri::async_runtime::spawn_blocking(crate::runtime_diagnostics::binary_build_id)
            .await
            .unwrap();
        let shutdown = writer.clone();
        tauri::async_runtime::spawn_blocking(move || {
            shutdown.shutdown();
            shutdown.wait_for_shutdown_staging();
        })
        .await
        .unwrap();
        assert!(handoff.is_staged());
        assert_eq!(db.replay_pending_history().unwrap(), 1);
        assert!(db
            .completed_call_report(&report.report_id.to_string())
            .unwrap()
            .is_some());
        drop(writer);
        drop(db);
        let _ = std::fs::remove_file(path);
    }
    #[tokio::test]
    async fn deleting_during_a_delayed_handoff_waits_and_prevents_reappearance() {
        for delete_one in [false, true] {
            let path = std::env::temp_dir().join(format!(
                "calltrix-history-delete-{}.db",
                uuid::Uuid::new_v4()
            ));
            let db = Arc::new(Database::open(&path).unwrap());
            let writer = HistoryWriter::start(db.clone(), uuid::Uuid::new_v4(), || {});
            let record: CallRecord =
                serde_json::from_str(include_str!("../../tests/contract/call_record.json"))
                    .unwrap();
            let id = record.id.clone();
            let (entered, entered_rx) = tokio::sync::oneshot::channel();
            let (release, release_rx) = std::sync::mpsc::channel();
            let submit_writer = writer.clone();
            let submission = tokio::spawn(async move {
                submit_writer
                    .stage_and_enqueue(
                        record.id.clone(),
                        &HistoryHandoff::new(Instant::now()),
                        move |db| {
                            let _ = entered.send(());
                            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                            db.stage_call_history(&record, None)
                        },
                    )
                    .await
            });
            entered_rx.await.unwrap();
            let delete_writer = writer.clone();
            let mut deletion = tokio::spawn(async move {
                if delete_one {
                    delete_writer.delete(id).await
                } else {
                    delete_writer.clear().await
                }
            });
            assert!(
                tokio::time::timeout(Duration::from_millis(30), &mut deletion)
                    .await
                    .is_err()
            );
            release.send(()).unwrap();
            assert!(submission.await.unwrap());
            deletion.await.unwrap().unwrap();
            assert!(db.get_call_history(None).unwrap().is_empty());
            assert_eq!(db.replay_pending_history().unwrap(), 0);
            writer.shutdown();
            drop(writer);
            drop(db);
            let _ = std::fs::remove_file(path);
        }
    }
    #[test]
    fn retries_temporary_errors_and_bounds_permanent_errors() {
        let mut attempts = 0;
        let mut delays = Vec::new();
        assert_eq!(
            retry(
                || {
                    attempts += 1;
                    if attempts == 1 {
                        Err(())
                    } else {
                        Ok(7)
                    }
                },
                |d| delays.push(d)
            ),
            Ok(7)
        );
        assert_eq!(attempts, 2);
        assert_eq!(delays, vec![Duration::from_millis(100)]);
        attempts = 0;
        assert_eq!(
            retry(
                || {
                    attempts += 1;
                    Err::<(), _>(())
                },
                |_| {}
            ),
            Err(())
        );
        assert_eq!(attempts, 3);
    }

    #[tokio::test]
    async fn duplicate_submission_commits_once_and_shutdown_retains_staged_work() {
        let path =
            std::env::temp_dir().join(format!("calltrix-history-{}.db", uuid::Uuid::new_v4()));
        let db = Arc::new(Database::open(&path).unwrap());
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let writer = HistoryWriter::start(db.clone(), uuid::Uuid::new_v4(), move || {
            let _ = sender.send(());
        });
        let record: CallRecord =
            serde_json::from_str(include_str!("../../tests/contract/call_record.json")).unwrap();
        let staged = HistoryHandoff::new(Instant::now());
        let (first, second) = tokio::join!(
            writer.submit(record.clone(), None, &staged),
            writer.submit(record.clone(), None, &staged)
        );
        assert!(first && second);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), receiver.recv())
                .await
                .unwrap(),
            Some(())
        );
        assert_eq!(db.get_call_history(None).unwrap().len(), 1);
        writer.delete(record.id.clone()).await.unwrap();
        assert!(writer.submit(record.clone(), None, &staged).await);
        assert!(db.get_call_history(None).unwrap().is_empty());
        assert_eq!(db.replay_pending_history().unwrap(), 0);
        writer.shutdown();
        let mut next = record;
        next.id = uuid::Uuid::new_v4().to_string();
        assert!(
            writer
                .submit(next, None, &HistoryHandoff::new(Instant::now()))
                .await
        );
        assert_eq!(db.replay_pending_history().unwrap(), 1);
        assert_eq!(db.get_call_history(None).unwrap().len(), 1);
        drop(writer);
        drop(db);
        let _ = std::fs::remove_file(path);
    }
}
