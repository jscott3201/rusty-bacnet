//! Storage for the BACnet/SC port tests (#2852), and a watch on what guard
//! a link or a storage call is made under.
use super::*;
use bacnet_objects::network_port::{ScPortPersistence, ScPortSaveError, ScPortSnapshot};
use bacnet_types::error::Refusal;
use std::sync::{Condvar, OnceLock};

/// How long a check that the database is free looks for a moment it is,
/// past the server's own tasks, which take its guards now and then.
pub(super) const FREE_WITHIN: Duration = Duration::from_millis(200);

/// Notes, for each call made, whether the database was free of every
/// guard then.
#[derive(Clone, Default)]
pub(super) struct Guards(Arc<Watched>);

#[derive(Default)]
pub(super) struct Watched {
    db: OnceLock<Arc<RwLock<ObjectDatabase>>>,
    seen: StdMutex<Vec<(&'static str, bool)>>,
}

impl Guards {
    pub(super) fn watch(&self, db: &Arc<RwLock<ObjectDatabase>>) {
        let _ = self.0.db.set(Arc::clone(db));
    }

    pub(super) fn note(&self, what: &'static str) {
        let free = (self.0.db.get()).is_none_or(|db| db.try_write().is_ok());
        self.0.seen.lock().unwrap().push((what, free));
    }

    /// [`note`](Self::note), for a call made off the runtime's thread, as
    /// a save on the blocking pool is: the server's own tasks run on
    /// meanwhile and may hold a guard for a moment, so the database counts
    /// as free when it is free once within [`FREE_WITHIN`]. A guard the
    /// caller holds across the call is held all that time.
    pub(super) fn note_off_runtime(&self, what: &'static str) {
        let free = (self.0.db.get()).is_none_or(|db| {
            let began = std::time::Instant::now();
            loop {
                if db.try_write().is_ok() {
                    break true;
                }
                if began.elapsed() >= FREE_WITHIN {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        self.0.seen.lock().unwrap().push((what, free));
    }

    /// Every call noted, in order.
    pub(super) fn order(&self) -> Vec<&'static str> {
        let seen = self.0.seen.lock().unwrap();
        seen.iter().map(|(noted, _)| *noted).collect()
    }

    /// For each call noted as `what`, whether the database was free.
    pub(super) fn seen(&self, what: &str) -> Vec<bool> {
        let seen = self.0.seen.lock().unwrap();
        seen.iter()
            .filter(|(noted, _)| *noted == what)
            .map(|(_, free)| *free)
            .collect()
    }
}

/// Storage that keeps what each port was given, fails the saves a test
/// names, can be storage that never makes one durable, can hold a save
/// until the test lets it go, and notes the guard each save is made under.
#[derive(Default)]
pub(super) struct Store {
    saved: StdMutex<Vec<(ObjectIdentifier, ScPortSnapshot)>>,
    /// The saves that fail, counted from one.
    failing: StdMutex<Vec<usize>>,
    /// Set, no save can ever be made durable, for this reason.
    never: StdMutex<Option<&'static str>>,
    saves: AtomicUsize,
    pub(super) guards: Guards,
    /// Set, a save waits until it is cleared.
    held: (StdMutex<bool>, Condvar),
    /// Set, every load fails with these words.
    load_error: StdMutex<Option<&'static str>>,
}

impl Store {
    /// Storage that notes its saves in `guards`, beside a link's calls.
    pub(super) fn noting(guards: Guards) -> Self {
        Self {
            guards,
            ..Self::default()
        }
    }

    /// Fail the saves numbered `saves`, counted from one.
    pub(super) fn fail(&self, saves: &[usize]) {
        *self.failing.lock().unwrap() = saves.to_vec();
    }

    /// Storage that can never make a save durable, for the reason `why`.
    pub(super) fn never_durable(why: &'static str) -> Self {
        Self {
            never: StdMutex::new(Some(why)),
            ..Self::default()
        }
    }

    pub(super) fn saves(&self) -> usize {
        self.saves.load(Ordering::SeqCst)
    }

    /// What `port`'s storage holds.
    pub(super) fn stored(&self, port: ObjectIdentifier) -> Option<ScPortSnapshot> {
        let saved = self.saved.lock().unwrap();
        (saved.iter().find(|(at, _)| *at == port)).map(|(_, snapshot)| snapshot.clone())
    }

    /// Have `port`'s storage hold `snapshot`, as an earlier run left it.
    pub(super) fn put(&self, port: ObjectIdentifier, snapshot: ScPortSnapshot) {
        let mut saved = self.saved.lock().unwrap();
        saved.retain(|(at, _)| *at != port);
        saved.push((port, snapshot));
    }

    /// Fail every load from now with `error`'s words.
    pub(super) fn fail_loads(&self, error: &'static str) {
        *self.load_error.lock().unwrap() = Some(error);
    }

    /// Hold every save from now until [`release`](Self::release).
    pub(super) fn hold(&self) {
        *self.held.0.lock().unwrap() = true;
    }

    pub(super) fn release(&self) {
        *self.held.0.lock().unwrap() = false;
        self.held.1.notify_all();
    }

    /// Return once a save has begun.
    pub(super) async fn begun(&self) {
        while self.guards.seen("save").is_empty() {
            tokio::task::yield_now().await;
        }
    }
}

/// Lets every save of a [`Store`] go as it drops, so a test that fails
/// while storage holds a save leaves no blocking thread, and with it the
/// test's runtime, waiting.
pub(super) struct Releases(pub(super) Arc<Store>);

impl Drop for Releases {
    fn drop(&mut self) {
        self.0.release();
    }
}

impl ScPortPersistence for Store {
    fn load(&self, port: ObjectIdentifier) -> Result<Option<ScPortSnapshot>, Error> {
        self.guards.note_off_runtime("load");
        match *self.load_error.lock().unwrap() {
            Some(error) => Err(std::io::Error::other(error).into()),
            None => Ok(self.stored(port)),
        }
    }

    fn save(
        &self,
        port: ObjectIdentifier,
        snapshot: &ScPortSnapshot,
    ) -> Result<(), ScPortSaveError> {
        self.guards.note_off_runtime("save");
        let held = self.held.0.lock().unwrap();
        drop(self.held.1.wait_while(held, |held| *held).unwrap());
        let save = self.saves.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(why) = *self.never.lock().unwrap() {
            return Err(ScPortSaveError::NeverDurable(Refusal::new(why)));
        }
        if self.failing.lock().unwrap().contains(&save) {
            return Err(std::io::Error::other("the disk is full").into());
        }
        let mut saved = self.saved.lock().unwrap();
        saved.retain(|(at, _)| *at != port);
        saved.push((port, snapshot.clone()));
        Ok(())
    }
}
