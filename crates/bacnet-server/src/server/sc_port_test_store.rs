//! Storage for the BACnet/SC port tests (#2852), and a watch on what guard
//! a link or a storage call is made under.
use super::*;
use bacnet_objects::network_port::{ScPortPersistence, ScPortSnapshot};
use std::sync::{Condvar, OnceLock};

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
/// names, can hold a save until the test lets it go, and notes the guard
/// each save is made under.
#[derive(Default)]
pub(super) struct Store {
    saved: StdMutex<Vec<(ObjectIdentifier, ScPortSnapshot)>>,
    /// The saves that fail, counted from one.
    failing: StdMutex<Vec<usize>>,
    saves: AtomicUsize,
    pub(super) guards: Guards,
    /// Set, a save waits until it is cleared.
    held: (StdMutex<bool>, Condvar),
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

    pub(super) fn saves(&self) -> usize {
        self.saves.load(Ordering::SeqCst)
    }

    /// What `port`'s storage holds.
    pub(super) fn stored(&self, port: ObjectIdentifier) -> Option<ScPortSnapshot> {
        let saved = self.saved.lock().unwrap();
        (saved.iter().find(|(at, _)| *at == port)).map(|(_, snapshot)| snapshot.clone())
    }

    /// Hold every save from now until [`release`](Self::release).
    pub(super) fn hold(&self) {
        *self.held.0.lock().unwrap() = true;
    }

    pub(super) fn release(&self) {
        *self.held.0.lock().unwrap() = false;
        self.held.1.notify_all();
    }
}

impl ScPortPersistence for Store {
    fn load(&self, port: ObjectIdentifier) -> Result<Option<ScPortSnapshot>, Error> {
        Ok(self.stored(port))
    }

    fn save(&self, port: ObjectIdentifier, snapshot: &ScPortSnapshot) -> Result<(), Error> {
        self.guards.note("save");
        let held = self.held.0.lock().unwrap();
        drop(self.held.1.wait_while(held, |held| *held).unwrap());
        let save = self.saves.fetch_add(1, Ordering::SeqCst) + 1;
        if self.failing.lock().unwrap().contains(&save) {
            return Err(std::io::Error::other("the disk is full").into());
        }
        let mut saved = self.saved.lock().unwrap();
        saved.retain(|(at, _)| *at != port);
        saved.push((port, snapshot.clone()));
        Ok(())
    }
}
