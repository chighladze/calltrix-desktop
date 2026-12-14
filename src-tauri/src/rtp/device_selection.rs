//! Device selection runs on control workers, never inside audio callbacks.
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::RwLock;

use crate::models::ActiveAudioDevice;

const PROBE_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct DeviceSelection {
    state: RwLock<SelectionState>,
}

#[derive(Default)]
struct SelectionState {
    requested: Option<String>,
    active_name: Option<String>,
    pending: bool,
}

impl DeviceSelection {
    pub(super) fn new(requested: Option<String>) -> Arc<Self> {
        Arc::new(Self {
            state: RwLock::new(SelectionState {
                requested: normalize(requested.as_deref()),
                active_name: None,
                pending: true,
            }),
        })
    }

    pub(super) fn request(&self, requested: Option<&str>) {
        let requested = normalize(requested);
        let mut state = self.state.write();
        if state.requested != requested {
            state.requested = requested;
            state.pending = true;
        }
    }

    pub(super) fn snapshot(&self) -> ActiveAudioDevice {
        let state = self.state.read();
        ActiveAudioDevice {
            active_name: state.active_name.clone(),
            switch_pending: state.pending,
            follows_default: state.requested.is_none(),
        }
    }
}

fn normalize(value: Option<&str>) -> Option<String> {
    value.filter(|value| !value.is_empty()).map(|value| {
        value
            .strip_prefix("input:")
            .or_else(|| value.strip_prefix("output:"))
            .unwrap_or(value)
            .to_string()
    })
}

/// Owns the resolved target for one worker. An explicit selection stays pinned;
/// system-default mode follows the OS only when the resolved endpoint changes.
pub(super) struct DeviceWatch {
    selection: Arc<DeviceSelection>,
    requested: Option<String>,
    pub(super) target: Option<String>,
    next_probe: Instant,
    confirmed: bool,
}

impl DeviceWatch {
    pub(super) fn new(selection: Arc<DeviceSelection>, name: String, now: Instant) -> Self {
        let requested = selection.state.read().requested.clone();
        Self {
            selection,
            requested,
            target: Some(name),
            next_probe: now,
            confirmed: false,
        }
    }

    pub(super) fn poll(
        &mut self,
        now: Instant,
        default_name: impl FnOnce() -> Option<String>,
    ) -> bool {
        if now < self.next_probe {
            return false;
        }
        self.next_probe = now + PROBE_INTERVAL;
        self.requested = self.selection.state.read().requested.clone();
        let target = self.requested.clone().or_else(default_name);
        if target != self.target {
            self.target = target;
            self.unavailable();
            true
        } else {
            if self.confirmed {
                self.confirmed = false;
                self.confirm();
            }
            false
        }
    }

    pub(super) fn unavailable(&mut self) {
        self.confirmed = false;
        let mut state = self.selection.state.write();
        state.active_name = None;
        state.pending = true;
    }

    /// Call only after callbacks from the replacement runtime have progressed.
    pub(super) fn confirm(&mut self) {
        if self.confirmed || self.target.is_none() {
            return;
        }
        let mut state = self.selection.state.write();
        state.active_name = self.target.clone();
        state.pending = state.requested != self.requested;
        self.confirmed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_change_waits_for_callbacks_and_probes_at_most_once_per_second() {
        let now = Instant::now();
        let selection = DeviceSelection::new(None);
        let mut watch = DeviceWatch::new(selection.clone(), "Built-in".into(), now);
        watch.confirm();
        assert!(watch.poll(now, || Some("Headset".into())));
        assert!(selection.snapshot().switch_pending);
        assert!(selection.snapshot().active_name.is_none());
        assert!(!watch.poll(now + Duration::from_millis(500), || panic!(
            "probe throttled"
        )));
        watch.confirm();
        assert_eq!(selection.snapshot().active_name.as_deref(), Some("Headset"));
        assert!(!selection.snapshot().switch_pending);
    }

    #[test]
    fn explicit_selection_ignores_default_changes_and_can_be_replaced_during_call() {
        let now = Instant::now();
        let selection = DeviceSelection::new(Some("input:Headset".into()));
        let mut watch = DeviceWatch::new(selection.clone(), "Headset".into(), now);
        watch.confirm();
        assert!(!watch.poll(now, || panic!("explicit device stays pinned")));
        selection.request(Some("input:USB"));
        assert!(selection.snapshot().switch_pending);
        assert!(watch.poll(now + PROBE_INTERVAL, || panic!("still explicit")));
        watch.confirm();
        assert_eq!(selection.snapshot().active_name.as_deref(), Some("USB"));
        selection.request(None);
        assert!(watch.poll(now + 2 * PROBE_INTERVAL, || Some("Built-in".into())));
    }

    #[test]
    fn missing_default_and_superseded_open_are_never_reported_as_applied() {
        let now = Instant::now();
        let selection = DeviceSelection::new(None);
        let mut watch = DeviceWatch::new(selection.clone(), "Built-in".into(), now);
        assert!(watch.poll(now, || None));
        watch.confirm();
        assert!(selection.snapshot().active_name.is_none());
        assert!(selection.snapshot().switch_pending);
        assert!(watch.poll(now + PROBE_INTERVAL, || Some("Headset".into())));
        selection.request(Some("input:USB"));
        watch.confirm();
        assert!(selection.snapshot().switch_pending);
        assert_eq!(selection.snapshot().active_name.as_deref(), Some("Headset"));
    }
}
