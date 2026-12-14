//! Single-owner capture recovery. Drivers and clocks are injected for tests.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const RETRY: Duration = Duration::from_secs(1);
const STALLED: Duration = Duration::from_secs(2);

pub(super) struct CaptureRecovery<R> {
    pub(super) runtime: Option<R>,
    pub(super) available: bool,
    next_attempt: Instant,
    last_progress: Instant,
    callbacks: u64,
}

impl<R> CaptureRecovery<R> {
    pub(super) fn replace(&mut self, now: Instant, callbacks: impl FnOnce() -> u64) {
        // Drop before reopen, fence old callback progress and retry immediately.
        self.runtime = None;
        self.available = false;
        self.callbacks = callbacks();
        self.last_progress = now;
        self.next_attempt = now;
    }

    pub(super) fn new(runtime: R, now: Instant, callbacks: u64) -> Self {
        Self {
            runtime: Some(runtime),
            available: false,
            next_attempt: now,
            last_progress: now,
            callbacks,
        }
    }

    pub(super) fn poll(
        &mut self,
        now: Instant,
        running: &AtomicBool,
        failed: bool,
        callbacks: u64,
        mut open: impl FnMut() -> Option<R>,
    ) {
        if !running.load(Ordering::Acquire) {
            self.runtime = None;
            self.available = false;
            return;
        }
        if callbacks != self.callbacks {
            self.callbacks = callbacks;
            self.last_progress = now;
            self.available = self.runtime.is_some();
        }
        if self.runtime.is_some()
            && (failed || now.saturating_duration_since(self.last_progress) >= STALLED)
        {
            // Drop the old driver before opening another one. Errors do not
            // postpone retry forever or create competing capture workers.
            self.runtime = None;
            self.available = false;
            self.next_attempt = now + RETRY;
        }
        if self.runtime.is_none() && now >= self.next_attempt {
            self.next_attempt = now + RETRY;
            let runtime = open();
            if running.load(Ordering::Acquire) {
                self.runtime = runtime;
                self.last_progress = now;
                // Opening a stream is not evidence of live callbacks.
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;
    struct Driver(Arc<AtomicUsize>);
    impl Driver {
        fn new(active: &Arc<AtomicUsize>) -> Self {
            assert_eq!(active.fetch_add(1, Ordering::SeqCst), 0);
            Self(active.clone())
        }
    }
    impl Drop for Driver {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn loss_retries_at_most_once_per_second_and_return_waits_for_callbacks() {
        let now = Instant::now();
        let running = AtomicBool::new(true);
        let active = Arc::new(AtomicUsize::new(0));
        let mut state = CaptureRecovery::new(Driver::new(&active), now, 1);
        let mut attempts = 0;
        for ms in 0..3000 {
            state.poll(now + Duration::from_millis(ms), &running, true, 1, || {
                attempts += 1;
                None
            });
        }
        assert_eq!(attempts, 2);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert!(!state.available);
        state.poll(now + Duration::from_secs(3), &running, false, 1, || {
            Some(Driver::new(&active))
        });
        assert!(!state.available);
        state.poll(
            now + Duration::from_millis(3100),
            &running,
            false,
            2,
            || panic!("already open"),
        );
        assert!(state.available);
        running.store(false, Ordering::Release);
        state.poll(now + Duration::from_secs(4), &running, false, 3, || {
            panic!("stopped")
        });
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn silent_driver_stall_and_hangup_during_open_release_every_resource() {
        let now = Instant::now();
        let running = AtomicBool::new(true);
        let active = Arc::new(AtomicUsize::new(0));
        let mut state = CaptureRecovery::new(Driver::new(&active), now, 0);
        state.poll(now + STALLED, &running, false, 0, || panic!("backoff"));
        assert_eq!(active.load(Ordering::SeqCst), 0);
        state.poll(now + STALLED + RETRY, &running, false, 0, || {
            running.store(false, Ordering::Release);
            Some(Driver::new(&active))
        });
        assert!(state.runtime.is_none());
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn selection_replaces_one_driver_and_requires_new_callback_progress() {
        let now = Instant::now();
        let running = AtomicBool::new(true);
        let active = Arc::new(AtomicUsize::new(0));
        let mut state = CaptureRecovery::new(Driver::new(&active), now, 10);
        state.poll(now, &running, false, 11, || panic!("already open"));
        assert!(state.available);
        state.replace(now, || {
            assert_eq!(active.load(Ordering::SeqCst), 0);
            12 // Include any final progress from the retired driver.
        });
        state.poll(now, &running, false, 12, || Some(Driver::new(&active)));
        assert_eq!(active.load(Ordering::SeqCst), 1);
        assert!(!state.available);
        state.poll(now, &running, false, 13, || panic!("already replaced"));
        assert!(state.available);
        state.replace(now, || 13);
        running.store(false, Ordering::Release);
        state.poll(now, &running, false, 13, || panic!("hung up during switch"));
        assert!(state.runtime.is_none());
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }
}
