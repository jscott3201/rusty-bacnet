//! How often a hub's schedulers go round their loops (#3188).

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::time::Instant;

/// The turns so far, and, once above zero, the most there may be: the next
/// panics the scheduler. One that turns without end keeps the paused clock
/// from moving, so a test's bounded waits never fire; this stops it, and
/// they do.
#[derive(Debug, Default)]
pub(in crate::watch) struct Turns {
    count: AtomicUsize,
    most: AtomicUsize,
    /// Since when the device counts as silent, as the last turn found it.
    silent: Mutex<Option<Instant>>,
}

impl Turns {
    /// A turn begins, the device counting as `silent` or not.
    pub(in crate::watch) fn count(&self, silent: bool) {
        let mut since = self.silent.lock().unwrap();
        *since = silent.then(|| since.unwrap_or_else(Instant::now));
        drop(since);
        let count = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        let most = self.most.load(Ordering::Relaxed);
        assert!(
            most == 0 || count <= most,
            "{most} turns: the scheduler turns without end"
        );
    }

    pub(in crate::watch) fn so_far(&self) -> usize {
        self.count.load(Ordering::Relaxed)
    }

    pub(in crate::watch) fn silent_since(&self) -> Option<Instant> {
        *self.silent.lock().unwrap()
    }

    pub(in crate::watch) fn stop_after(&self, most: usize) {
        self.most.store(most, Ordering::Relaxed);
    }
}
