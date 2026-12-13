//! Audit Log storage in memory for tests, here and in the crates above
//! (#2921): files seeded with a state as 0.16 left it, and the state a
//! start would serve from files. Test support, not a stable API.

use alloc::sync::Arc;

use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

use super::AuditLogSnapshot;
use crate::log_persistence::store::audit::AuditLogs;
use crate::log_persistence::store::family::ImageFamily;
use crate::log_persistence::store::replay::{SlotRead, recover};
use crate::log_persistence::{LogStorage, MemoryLogFiles, MemoryLogStorage};

/// Files holding `snapshot` as 0.16 left it: its image in the slot its
/// generation names, and no journal. A log opened on them serves the
/// snapshot, and its start writes it again as an image of this build's.
///
/// # Panics
///
/// When the snapshot does not encode.
pub fn seeded(snapshot: &AuditLogSnapshot) -> MemoryLogFiles {
    let files = MemoryLogFiles::new();
    let image = crate::snapshot::audit_log::encode(snapshot).expect("the seed encodes");
    let slot = usize::from(snapshot.generation % 2 == 1);
    files.set_slot(slot, Some(image));
    files
}

/// Storage in memory on `files`, as a log takes it.
pub fn storage(files: &MemoryLogFiles) -> Arc<dyn LogStorage> {
    Arc::new(MemoryLogStorage::new(files.clone()))
}

/// Storage in memory on new files, as a log takes it.
pub fn memory() -> Arc<dyn LogStorage> {
    storage(&MemoryLogFiles::new())
}

/// The state a start would serve from `files` for the Audit Log
/// `object`: `None` when they hold no image.
///
/// # Errors
///
/// What the start would refuse the files with.
pub fn stored(
    files: &MemoryLogFiles,
    object: ObjectIdentifier,
) -> Result<Option<AuditLogSnapshot>, Error> {
    let slots = [files.slot(0), files.slot(1)];
    let journal = files.journal().unwrap_or_default();
    let [first, second] = &slots;
    let most = AuditLogs::MAX_IMAGE_OCTETS;
    let recovered = recover::<AuditLogs>(
        object,
        [
            SlotRead::of(first.as_deref(), most),
            SlotRead::of(second.as_deref(), most),
        ],
        Some(&journal),
    )?;
    Ok(recovered.snapshot)
}

/// What a start would serve from `files` for the Audit Log whose image
/// they hold, named by its header; `None` when they hold no image of one.
///
/// # Panics
///
/// When the start would refuse the files.
pub fn served(files: &MemoryLogFiles) -> Option<AuditLogSnapshot> {
    // The header: an 8-octet tag, a 2-octet version, the object.
    let object = [files.slot(0), files.slot(1)]
        .into_iter()
        .flatten()
        .find_map(|slot| ObjectIdentifier::decode(slot.get(10..14)?).ok())?;
    stored(files, object).expect("a start takes the files")
}

#[cfg(feature = "std")]
pub use held::HeldAuditStorage;

#[cfg(feature = "std")]
mod held {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;

    use bacnet_types::error::Error;

    use super::{AuditLogSnapshot, LogStorage, MemoryLogFiles, MemoryLogStorage};
    use crate::log_persistence::{LogLimits, LogOpened, LogPart};
    use crate::snapshot::journal::{MARK_LEN, TRANSACTIONS_OFFSET};
    use bacnet_types::sync::MutexExt;

    type Hold = (mpsc::Sender<()>, mpsc::Receiver<()>);

    /// An Audit Log's storage in memory whose journal synchronizations,
    /// one a change the log stores, are counted and can fail, or wait
    /// until the test lets each one go. A log built on it after the one
    /// before was dropped opens the same files, as a restart does.
    #[derive(Default)]
    pub struct HeldAuditStorage {
        /// Fail every append and journal sync while set. An image from
        /// memory still lands, so the change after a failed one reaches
        /// storage again.
        pub fail: AtomicBool,
        /// Fail the start of every image while set: a log whose storage
        /// failed then goes on refusing records until it is cleared and
        /// an image lands.
        pub fail_images: AtomicBool,
        /// The journal synchronizations that succeeded.
        pub commits: AtomicUsize,
        hold: std::sync::Mutex<Option<Hold>>,
        files: MemoryLogFiles,
        open: std::sync::Mutex<Option<MemoryLogStorage>>,
    }

    impl HeldAuditStorage {
        /// Storage on files holding `snapshot` as 0.16 left it.
        pub fn seeded(snapshot: &AuditLogSnapshot) -> Self {
            Self {
                files: super::seeded(snapshot),
                ..Self::default()
            }
        }

        /// The files it keeps.
        pub fn files(&self) -> &MemoryLogFiles {
            &self.files
        }

        /// Make every later sync report on the first channel and wait for
        /// a message on the second.
        pub fn hold(&self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
            let (started, started_rx) = mpsc::channel();
            let (go, go_rx) = mpsc::channel();
            *self.hold.locked() = Some((started, go_rx));
            (started_rx, go)
        }

        /// What a start would serve from the files now, its generation
        /// zero, since only an image's write moves it; `None` before the
        /// first image.
        pub fn snapshot(&self) -> Option<AuditLogSnapshot> {
            super::served(&self.files).map(|snapshot| AuditLogSnapshot {
                generation: 0,
                ..snapshot
            })
        }

        /// What a start would serve from the files now, its generation
        /// zero.
        ///
        /// # Panics
        ///
        /// When they hold no image.
        pub fn committed(&self) -> AuditLogSnapshot {
            self.snapshot().expect("an image")
        }

        fn with<T>(
            &self,
            call: impl FnOnce(&MemoryLogStorage) -> Result<T, Error>,
        ) -> Result<T, Error> {
            call(self.open.locked().as_ref().expect("the storage is open"))
        }

        fn failed(&self, what: &'static str) -> Result<(), Error> {
            if self.fail.load(Ordering::SeqCst) {
                return Err(crate::snapshot::backend_failed(what).into());
            }
            Ok(())
        }
    }

    impl LogStorage for HeldAuditStorage {
        fn open(
            &self,
            blank_journal: &[u8; TRANSACTIONS_OFFSET],
            limits: LogLimits,
        ) -> Result<LogOpened, Error> {
            let mut open = self.open.locked();
            // The log before has dropped; let go of what it held.
            *open = None;
            let storage = MemoryLogStorage::new(self.files.clone());
            let lengths = storage.open(blank_journal, limits)?;
            *open = Some(storage);
            Ok(lengths)
        }

        fn read(&self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
            self.with(|storage| storage.read(part, offset, buffer))
        }

        fn append(&self, transactions: &[u8]) -> Result<(), Error> {
            self.failed("injected append failure")?;
            self.with(|storage| storage.append(transactions))
        }

        fn sync(&self) -> Result<(), Error> {
            if let Some((started, go)) = &*self.hold.locked() {
                let _ = started.send(());
                let _ = go.recv();
            }
            self.failed("injected sync failure")?;
            self.with(|storage| storage.sync())?;
            self.commits.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn cut_journal(&self, len: usize) -> Result<(), Error> {
            self.with(|storage| storage.cut_journal(len))
        }

        fn begin_image(&self, spare: usize) -> Result<(), Error> {
            if self.fail_images.load(Ordering::SeqCst) {
                return Err(crate::snapshot::backend_failed("injected image failure").into());
            }
            self.with(|storage| storage.begin_image(spare))
        }

        fn write_image(&self, chunk: &[u8]) -> Result<(), Error> {
            self.with(|storage| storage.write_image(chunk))
        }

        fn finish_image(&self) -> Result<(), Error> {
            self.with(|storage| storage.finish_image())
        }

        fn abandon_image(&self) -> Result<(), Error> {
            self.with(|storage| storage.abandon_image())
        }

        fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error> {
            self.with(|storage| storage.empty_journal(mark))
        }

        fn keep_damaged(&self, most: usize) -> Result<(), Error> {
            self.with(|storage| storage.keep_damaged(most))
        }

        fn close(&self) {
            if let Some(storage) = &*self.open.locked() {
                storage.close();
            }
        }
    }
}
