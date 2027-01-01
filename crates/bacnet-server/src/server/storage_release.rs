//! What `stop()` does about storage that shuts other openers out
//! (#2921): the wait for a held database guard, and having every object
//! let go of its storage once its saves have run
//! ([`DurableWrites::release_storage`](bacnet_objects::durable::DurableWrites::release_storage)),
//! with the storage calls off the guard.

use std::sync::Arc;
use std::time::Duration;

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::durable::StorageRelease;
use bacnet_types::error::{Error, PersistenceError, PersistenceErrorKind};
use bacnet_types::primitives::ObjectIdentifier;
use tokio::sync::RwLock;

use super::{SLOW_SAVE_REPEAT, SLOW_SAVE_WARNING, note_slow_saves};

/// The database's write guard for `stop()`: at once when it is free.
/// When it is held and the database has logs to let go of
/// ([`logs_at_stop`]), the guard is waited for, for what is left of
/// `guard_wait`, which the wait is taken off: a guard held for a moment,
/// as a read in flight is, lets go well inside it; one the application
/// keeps does not, and a warning then names the logs. Only the guard is
/// timed, never storage. `None` when `stop()` goes on without the guard.
pub(super) async fn guard_at_stop(
    db: &Arc<RwLock<ObjectDatabase>>,
    guard_wait: &mut Duration,
) -> Option<tokio::sync::OwnedRwLockWriteGuard<ObjectDatabase>> {
    if let Ok(guard) = Arc::clone(db).try_write_owned() {
        return Some(guard);
    }
    // Asked before this queues for the guard, which would shut the read
    // out. With no log to let go of there is nothing to wait for (#2617).
    let logs = logs_at_stop(db)?;
    let started = tokio::time::Instant::now();
    let waited = tokio::time::timeout(*guard_wait, Arc::clone(db).write_owned()).await;
    *guard_wait = guard_wait.saturating_sub(started.elapsed());
    if waited.is_err() {
        warn_still_held(&logs);
    }
    waited.ok()
}

/// How long `stop()` waits for the database guard before its objects let
/// go of their storage: the bound `stop()` gives a dropped write's release
/// tasks ([`StageReleases`](super::StageReleases)).
pub(in crate::server) const RELEASE_GUARD_WAIT: Duration = Duration::from_secs(5);

/// Have every object let go of its storage, once its saves have run: a
/// log's lock file is then free when `stop()` returns, so the same files
/// can be opened again at once, by this process too, whoever still holds
/// the server or its database (#2921).
///
/// The guard is taken as [`guard_at_stop`] says; without it a task lets
/// go of the storage once the database is free.
///
/// Under the guard each object only queues what it still has to save
/// and stops storing
/// ([`release_storage`](bacnet_objects::durable::DurableWrites::release_storage)). The storage
/// calls left (nothing after the saves `stop()` waited for, as a rule;
/// an image a failure left owing, or a record that landed since) and the
/// close run on the blocking pool with the guard let go. That wait has no
/// limit, as the wait for the saves has none: storage that hangs holds
/// `stop()` up, with the same warnings.
///
/// Returns the objects whose last saves failed ([`Unsaved`]); none when
/// a task was left to do the work.
pub(super) async fn release_storage(
    db: &Arc<RwLock<ObjectDatabase>>,
    mut guard_wait: Duration,
) -> Unsaved {
    let Some(mut guard) = guard_at_stop(db, &mut guard_wait).await else {
        release_when_free(db);
        return Unsaved::default();
    };
    let releases = take_releases(&mut guard);
    drop(guard);
    finish_releases(db, releases).await
}

/// The objects whose last saves failed as they let go of their storage at
/// `stop()`: their storage may hold less than they served. Each was logged
/// with its error as it was found.
#[derive(Debug, Default)]
pub(in crate::server) struct Unsaved(Vec<ObjectIdentifier>);

impl Unsaved {
    /// The error `stop()` returns for them, once everything else it does
    /// is done; `None` when every object's storage holds what it served.
    pub(in crate::server) fn into_error(self) -> Option<Error> {
        if self.0.is_empty() {
            return None;
        }
        let objects: Vec<String> = self.0.iter().map(ToString::to_string).collect();
        let failed = PersistenceError::new(
            PersistenceErrorKind::BackendFailed,
            "the server stopped, but storage may not hold everything these objects served: \
             their last saves failed",
        );
        Some(Error::Persistence(failed).with_context(&objects.join(", ")))
    }
}

/// The logs `stop()` has to wait for while the database is held: `None`
/// when it can be read and no object in it holds storage through a lock
/// ([`holds_storage_lock`](bacnet_objects::traits::BACnetObject::holds_storage_lock)),
/// so nothing there shuts another opener out and `stop()` does not wait
/// for the application (#2617). A database that cannot be read is taken
/// to hold some. A log without storage, and one that has let go of it,
/// hold none.
fn logs_at_stop(db: &Arc<RwLock<ObjectDatabase>>) -> Option<String> {
    let Ok(db) = db.try_read() else {
        return Some(String::from("(the database is write-held)"));
    };
    let logs: Vec<String> = db
        .iter_objects()
        .filter(|(_, object)| object.holds_storage_lock())
        .map(|(oid, _)| oid.to_string())
        .collect();
    (!logs.is_empty()).then(|| logs.join(", "))
}

/// Warn that `logs` keep their storage past `stop()`.
fn warn_still_held(logs: &str) {
    tracing::warn!(
        logs = %logs,
        "The database is still held at stop(): these logs keep their storage open until \
         it is free, and a log built on the same storage before then is refused"
    );
}

/// Let go of the objects' storage from a task, once the database is free.
/// A runtime that shuts down first drops the task, which is logged; the
/// objects then let go as they drop.
fn release_when_free(db: &Arc<RwLock<ObjectDatabase>>) {
    let db = Arc::clone(db);
    tokio::spawn(async move {
        let mut waiting = crate::command_lists::Waiting(Some(
            "runtime dropped the task letting go of the objects' storage after stop(); \
             each object lets go of its storage when it is dropped",
        ));
        let releases = take_releases(&mut *db.write().await);
        waiting.0 = None;
        // Nobody is left to hand the failures to: each was logged.
        let _ = finish_releases(&db, releases).await;
        drop(crate::server::drop_database_off_runtime(db));
    });
}

/// Have each object in `db` stop storing, and collect what is left of
/// each one's release. No storage call is made here.
pub(super) fn take_releases(db: &mut ObjectDatabase) -> Vec<(ObjectIdentifier, StorageRelease)> {
    let mut releases = Vec::new();
    db.for_each_object_mut(|oid, object| {
        if let Some(release) = object
            .durable_writes()
            .and_then(|writes| writes.release_storage())
        {
            releases.push((oid, release));
        }
    });
    releases
}

/// Finish `releases` on the blocking pool: each waits for its object's
/// queued saves and closes its storage. While storage holds that up, warn
/// which objects are still at it, as [`wait_for_saves`](super::wait_for_saves)
/// does. An object whose last save failed is logged with the error, and
/// returned.
pub(super) async fn finish_releases(
    db: &Arc<RwLock<ObjectDatabase>>,
    releases: Vec<(ObjectIdentifier, StorageRelease)>,
) -> Unsaved {
    if releases.is_empty() {
        return Unsaved::default();
    }
    let objects: Vec<String> = releases.iter().map(|(oid, _)| oid.to_string()).collect();
    let mut all = tokio::task::spawn_blocking(move || {
        let mut unsaved = Vec::new();
        for (oid, release) in releases {
            if let Err(error) = release.finish() {
                tracing::warn!(
                    object = %oid,
                    %error,
                    "An object let go of its storage at stop() with its last save failed: \
                     storage may hold less than the object served"
                );
                unsaved.push(oid);
            }
        }
        Unsaved(unsaved)
    });
    let started = tokio::time::Instant::now();
    let mut warn_at = started + SLOW_SAVE_WARNING;
    loop {
        match tokio::time::timeout_at(warn_at, &mut all).await {
            // A pool that is gone, as when the runtime shuts down, ran
            // or dropped the closure: either finishes the releases.
            Ok(finished) => return finished.unwrap_or_default(),
            Err(_) => {
                tracing::warn!(
                    objects = %objects.join(", "),
                    waited_secs = started.elapsed().as_secs(),
                    "stop() is still waiting for storage to let go of these objects"
                );
                note_slow_saves(db);
                warn_at += SLOW_SAVE_REPEAT;
            }
        }
    }
}
