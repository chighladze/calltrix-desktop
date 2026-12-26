//! CPAL can block in a native driver. Never block the SIP executor on an
//! endpoint open, worker join or stream destruction. The opening thread
//! remains the owner through teardown, with no work queue on hangup.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::sync::oneshot;

const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const TIMED_OUT: &str = "Audio devices took too long to open. Check your devices and retry.";
const BUSY: &str = "Audio devices are still starting or stopping. Retry or restart Calltrix.";

// Match the call table's upper bound, including active calls. SIP serializes
// setup. Allow one retry while a driver is stuck opening or shutting down.
const MAX_SUPERVISORS: usize = 64;
const MAX_TRANSITIONS: usize = 2;
static OPENERS: Openers = Openers::new();

struct Openers(Mutex<Vec<Supervisor>>);

struct Supervisor {
    handle: JoinHandle<()>,
    attempt: Attempt,
}

#[derive(Clone)]
pub(super) struct Attempt {
    pub(super) running: Arc<AtomicBool>,
    delivered: Arc<AtomicBool>,
    deadline: Instant,
}

impl Attempt {
    pub(super) fn check(&self) -> Result<(), String> {
        if !self.running.load(Ordering::Acquire) || Instant::now() >= self.deadline {
            return Err(TIMED_OUT.into());
        }
        Ok(())
    }

    pub(super) fn control(&self) -> Control {
        Control {
            running: self.running.clone(),
            owner: std::thread::current(),
        }
    }
}

/// The session retains no device lifetime guards or join handles. Closing
/// the gate is synchronous, even when the native thread is still in CPAL.
pub(super) struct Control {
    running: Arc<AtomicBool>,
    owner: std::thread::Thread,
}

impl Control {
    pub(super) fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub(super) fn stop(&self) -> bool {
        let was_running = self.running.swap(false, Ordering::SeqCst);
        if was_running {
            self.owner.unpark();
        }
        was_running
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.stop();
    }
}

// Only a weak reference crosses the asynchronous channel. If the waiter is
// cancelled concurrently with delivery, closing streams and joining workers
// for an unclaimed session still happen on the opening thread.
struct Pending<T> {
    attempt: Attempt,
    ready: oneshot::Receiver<Result<Weak<T>, String>>,
    accepted: Option<mpsc::SyncSender<()>>,
}

impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        if self.accepted.is_some() {
            self.attempt.running.store(false, Ordering::Release);
        }
    }
}

impl<T> Pending<T> {
    async fn wait(mut self) -> Result<Arc<T>, String> {
        let result = tokio::time::timeout_at(self.attempt.deadline.into(), &mut self.ready)
            .await
            .map_err(|_| TIMED_OUT)?
            .map_err(|_| "Audio setup worker stopped")??;
        self.attempt.check()?;
        let session = result.upgrade().ok_or(TIMED_OUT)?;
        self.attempt.delivered.store(true, Ordering::Release);
        if let Some(accepted) = self.accepted.take() {
            let _ = accepted.try_send(());
        }
        Ok(session)
    }
}

impl Openers {
    const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn begin<T: Send + Sync + 'static, C: FnOnce()>(
        &self,
        open: impl FnOnce(&Attempt) -> Result<(Arc<T>, C), String> + Send + 'static,
    ) -> Result<Pending<T>, String> {
        let mut slots = self.0.lock();
        let in_transition = slots
            .iter()
            .filter(|slot| {
                !slot.handle.is_finished()
                    && (!slot.attempt.delivered.load(Ordering::Acquire)
                        || !slot.attempt.running.load(Ordering::Acquire))
            })
            .count();
        if in_transition >= MAX_TRANSITIONS {
            return Err(BUSY.into());
        }
        let previous = slots
            .iter()
            .position(|slot| slot.handle.is_finished())
            .map(|index| slots.swap_remove(index).handle);
        if slots.len() >= MAX_SUPERVISORS {
            return Err(BUSY.into());
        }
        let attempt = Attempt {
            running: Arc::new(AtomicBool::new(true)),
            delivered: Arc::new(AtomicBool::new(false)),
            deadline: Instant::now() + OPEN_TIMEOUT,
        };
        let worker = attempt.clone();
        let (send, ready) = oneshot::channel();
        let (accepted, release) = mpsc::sync_channel(1);
        let handle = std::thread::Builder::new()
            .name("rtp-session".into())
            .spawn(move || {
                // Even the last OS thread-local destructors run off Tokio.
                if let Some(previous) = previous {
                    let _ = previous.join();
                }
                match worker.check().and_then(|()| open(&worker)) {
                    Ok((session, cleanup)) => {
                        if send.send(Ok(Arc::downgrade(&session))).is_ok() {
                            let _ = release.recv_timeout(
                                worker.deadline.saturating_duration_since(Instant::now()),
                            );
                        }
                        // The supervisor must not retain a strong session
                        // reference while waiting for the last owner to drop.
                        drop(session);
                        while worker.running.load(Ordering::Acquire) {
                            std::thread::park();
                        }
                        cleanup();
                    }
                    Err(error) => {
                        let _ = send.send(Err(error));
                    }
                }
            })
            .map_err(|_| "Could not start the audio setup worker")?;
        slots.push(Supervisor {
            handle,
            attempt: attempt.clone(),
        });
        Ok(Pending {
            attempt,
            ready,
            accepted: Some(accepted),
        })
    }
}

pub(super) async fn open<T: Send + Sync + 'static, C: FnOnce()>(
    open: impl FnOnce(&Attempt) -> Result<(Arc<T>, C), String> + Send + 'static,
) -> Result<Arc<T>, String> {
    OPENERS.begin(open)?.wait().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn join_workers(workers: &Openers) {
        for slot in workers.0.lock().drain(..) {
            slot.handle.join().unwrap();
        }
    }

    type Prepared = (Arc<Control>, fn());

    fn prepare(attempt: &Attempt) -> Result<Prepared, String> {
        attempt.check()?;
        Ok((Arc::new(attempt.control()), || {}))
    }

    #[tokio::test]
    async fn accepted_open_keeps_the_session_running_and_propagates_driver_errors() {
        let workers = Openers::new();
        let pending = workers.begin(prepare).unwrap();
        let control = pending.wait().await.unwrap();
        assert!(control.is_running());
        drop(control);
        join_workers(&workers);
        let failed = workers
            .begin::<(), fn()>(|_| Err("device unavailable".into()))
            .unwrap();
        assert_eq!(failed.wait().await.unwrap_err(), "device unavailable");
        join_workers(&workers);
    }

    #[tokio::test]
    async fn timeout_and_cancellation_stop_progress_and_bound_stalled_opens() {
        let workers = Openers::new();
        let mut releases = Vec::new();
        for timeout in [true, false] {
            let (started, entered) = oneshot::channel();
            let (release, blocked) = mpsc::channel();
            releases.push(release);
            let mut pending = workers
                .begin(move |attempt| {
                    started.send(()).unwrap();
                    blocked.recv_timeout(OPEN_TIMEOUT).unwrap();
                    // The driver returned after ownership was cancelled.
                    assert!(attempt.check().is_err());
                    Ok((Arc::new(()), || {}))
                })
                .unwrap();
            entered.await.unwrap();
            let running = pending.attempt.running.clone();
            if timeout {
                pending.attempt.deadline = Instant::now();
                assert_eq!(pending.wait().await.unwrap_err(), TIMED_OUT);
            } else {
                drop(pending);
            }
            assert!(!running.load(Ordering::Acquire));
        }
        assert!(matches!(workers.begin(prepare), Err(error) if error == BUSY));
        for release in releases {
            release.send(()).unwrap();
        }
        join_workers(&workers);
        let retry = workers.begin(prepare).unwrap().wait().await.unwrap();
        assert!(retry.stop());
        assert!(!retry.stop());
        join_workers(&workers);
    }

    #[tokio::test]
    async fn cancelled_delivery_releases_unclaimed_session_on_the_native_worker() {
        struct Session(mpsc::Sender<std::thread::ThreadId>);
        impl Drop for Session {
            fn drop(&mut self) {
                self.0.send(std::thread::current().id()).unwrap();
            }
        }

        let workers = Openers::new();
        let (released, observed) = mpsc::channel();
        let mut pending = workers
            .begin(move |_| Ok((Arc::new(Session(released)), || {})))
            .unwrap();
        let worker = workers.0.lock()[0].handle.thread().id();
        let ready = (&mut pending.ready).await.unwrap().unwrap();
        drop(pending);
        join_workers(&workers);
        assert_eq!(observed.try_recv().unwrap(), worker);
        assert!(ready.upgrade().is_none());
    }

    #[tokio::test]
    async fn delayed_native_joins_never_block_stop_or_drop_and_bound_new_admission() {
        let workers = Openers::new();
        let mut releases = Vec::new();
        for explicit_stop in [true, false] {
            let (release, delayed) = mpsc::channel();
            let (joining, entered) = oneshot::channel();
            let pending = workers
                .begin(move |attempt| {
                    let native =
                        std::thread::spawn(move || delayed.recv_timeout(OPEN_TIMEOUT).unwrap());
                    let cleanup = move || {
                        joining.send(std::thread::current().id()).unwrap();
                        native.join().unwrap();
                    };
                    Ok((Arc::new(attempt.control()), cleanup))
                })
                .unwrap();
            let running = pending.attempt.running.clone();
            let session = pending.wait().await.unwrap();
            if explicit_stop {
                assert!(session.stop());
                assert!(!running.load(Ordering::Acquire));
            }
            drop(session);
            assert_ne!(entered.await.unwrap(), std::thread::current().id());
            assert!(!running.load(Ordering::Acquire));
            releases.push(release);
        }
        assert!(matches!(workers.begin(prepare), Err(error) if error == BUSY));
        for release in releases {
            release.send(()).unwrap();
        }
        join_workers(&workers);
        drop(workers.begin(prepare).unwrap().wait().await.unwrap());
        join_workers(&workers);
    }
}
