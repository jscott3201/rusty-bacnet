//! The lab device at rest between the requests to it. Its server looks at
//! its database a dozen times a second for its trend logs, event states and
//! lighting, though nothing there changes by itself: that was half the time
//! the hours of the random tests took. While the lab holds the database,
//! those tasks wait for it.

use std::sync::Arc;
use std::time::Duration;

use bacnet_objects::database::ObjectDatabase;
use tokio::sync::RwLock;
use tokio::task::JoinHandle;

use super::Quirks;

/// Holds `database` until something for the device comes
/// ([`Quirks::called`]), and again a moment later: on a paused clock that is
/// done by then, unless it waits for time itself.
pub(super) fn rest(database: &Arc<RwLock<ObjectDatabase>>, quirks: &Arc<Quirks>) -> JoinHandle<()> {
    let (database, quirks) = (Arc::clone(database), Arc::clone(quirks));
    tokio::spawn(async move {
        loop {
            let held = Arc::clone(&database).write_owned().await;
            quirks.called.notified().await;
            drop(held);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
}
