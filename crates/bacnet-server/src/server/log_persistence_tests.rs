//! A durable Trend Log under the running server (#1541, #2921): the
//! once-a-second operation pass synchronizes its journal when the interval
//! runs out, and `stop()` synchronizes it once more and waits for that.

use super::*;
use crate::server::cov_notifications_tests::recording_transport;
use crate::server::requests::log_reporting_durable_tests::HeldLogStorage;
use crate::server::test_transport::TestTransport;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_objects::log_persistence::{
    LogCommitCadence, LogLengths, LogLimits, LogPart, LogStorage, MemoryLogFiles, MemoryLogStorage,
};
use bacnet_objects::snapshot::journal::{MARK_LEN, TRANSACTIONS_OFFSET};
use bacnet_objects::traits::BACnetObject;
use bacnet_objects::trend::TrendLogObject;
use bacnet_types::constructed::{BACnetLogRecord, LogDatum};
use bacnet_types::primitives::{Date, Time};

/// The journal synchronizations `storage` has run.
fn syncs(storage: &HeldLogStorage) -> usize {
    storage.syncs()
}

/// Block until `storage` has run `count` synchronizations. The writer
/// thread runs them, so this waits on it off the runtime; the bound only
/// turns a missing one into a failure.
fn wait_for(storage: &HeldLogStorage, count: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while syncs(storage) < count {
        assert!(
            std::time::Instant::now() < deadline,
            "{count} synchronizations expected, got {}",
            syncs(storage)
        );
        std::thread::yield_now();
    }
}

fn record(hour: u8) -> BACnetLogRecord {
    BACnetLogRecord {
        date: Date {
            year: 126,
            month: 10,
            day: 20,
            day_of_week: 2,
        },
        time: Time {
            hour,
            minute: 0,
            second: 0,
            hundredths: 0,
        },
        log_datum: LogDatum::RealValue(f32::from(hour)),
        status_flags: None,
    }
}

async fn settle() {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn the_server_synchronizes_a_durable_log_on_its_interval_and_at_stop() {
    let storage = Arc::new(HeldLogStorage::default());
    let mut log = TrendLogObject::with_storage(1, "TL-1", 50, storage.clone()).unwrap();
    log.set_commit_cadence(LogCommitCadence {
        records: 1000,
        interval: Duration::from_secs(60),
    })
    .unwrap();
    log.add_record(record(1)).unwrap();
    let oid = log.object_identifier();
    let identity = bacnet_objects::DeviceIdentity::new(100, 0).unwrap();
    let device = DeviceObject::new(DeviceConfig {
        identity: identity.clone().with_name("Durable-log-device"),
        ..DeviceConfig::default()
    })
    .unwrap();
    let mut db = ObjectDatabase::new();
    db.add(Box::new(device)).unwrap();
    db.add(Box::new(log)).unwrap();
    let (transport, _sent) = recording_transport();
    let config = ServerConfig {
        device: identity,
        enable_event_enrollment: false,
        ..ServerConfig::default()
    };
    let mut server: BACnetServer<TestTransport> =
        BACnetServer::start(config, db, transport).await.unwrap();
    settle().await;

    // The pass at start began the interval; half of it synchronizes
    // nothing.
    tokio::time::advance(Duration::from_secs(30)).await;
    settle().await;
    assert_eq!(syncs(&storage), 0);
    tokio::time::advance(Duration::from_secs(31)).await;
    settle().await;
    let waiting = storage.clone();
    tokio::task::spawn_blocking(move || wait_for(&waiting, 1))
        .await
        .unwrap();
    assert_eq!(syncs(&storage), 1);

    // One more record, well short of the count and the interval: stop
    // synchronizes it, and has waited for that when it returns.
    server
        .database()
        .write()
        .await
        .get_mut(&oid)
        .unwrap()
        .log_buffer_mut()
        .unwrap()
        .add_trend_record(record(2))
        .unwrap();
    server.stop().await.unwrap();
    assert_eq!(syncs(&storage), 2);
}

/// A log's storage in memory whose journal synchronization waits while
/// the test holds the gate, and says when the writer has come to it.
struct GatedStorage {
    inner: MemoryLogStorage,
    /// Whether synchronizations wait, and the wait.
    shut: (std::sync::Mutex<bool>, std::sync::Condvar),
    reached: (std::sync::Mutex<bool>, std::sync::Condvar),
    /// Set by a test: appends and images fail from then on.
    broken: std::sync::atomic::AtomicBool,
}

impl GatedStorage {
    fn on(files: &MemoryLogFiles) -> Arc<Self> {
        Arc::new(Self {
            inner: MemoryLogStorage::new(files.clone()),
            shut: (std::sync::Mutex::new(false), std::sync::Condvar::new()),
            reached: (std::sync::Mutex::new(false), std::sync::Condvar::new()),
            broken: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Fail every append and every image from now on.
    fn break_writes(&self) {
        self.broken.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn broken(&self) -> Result<(), Error> {
        if self.broken.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(Error::limit_reached("the storage of this test is broken"));
        }
        Ok(())
    }

    /// Make synchronizations wait (`true`), or let them through.
    fn shut(&self, shut: bool) {
        *self.shut.0.lock().unwrap() = shut;
        self.shut.1.notify_all();
    }

    /// Block until the writer has come to a synchronization.
    fn wait_for_a_sync(&self) {
        let (reached, signal) = &self.reached;
        let mut reached = reached.lock().unwrap();
        while !*reached {
            reached = signal.wait(reached).unwrap();
        }
    }
}

impl LogStorage for GatedStorage {
    fn open(
        &self,
        blank_journal: &[u8; TRANSACTIONS_OFFSET],
        limits: LogLimits,
    ) -> Result<LogLengths, Error> {
        self.inner.open(blank_journal, limits)
    }

    fn read(&self, part: LogPart, offset: usize, buffer: &mut [u8]) -> Result<usize, Error> {
        self.inner.read(part, offset, buffer)
    }

    fn append(&self, transactions: &[u8]) -> Result<(), Error> {
        self.broken()?;
        self.inner.append(transactions)
    }

    fn sync(&self) -> Result<(), Error> {
        *self.reached.0.lock().unwrap() = true;
        self.reached.1.notify_all();
        let mut shut = self.shut.0.lock().unwrap();
        while *shut {
            shut = self.shut.1.wait(shut).unwrap();
        }
        drop(shut);
        self.inner.sync()
    }

    fn cut_journal(&self, len: usize) -> Result<(), Error> {
        self.inner.cut_journal(len)
    }

    fn begin_image(&self, spare: usize) -> Result<(), Error> {
        self.broken()?;
        self.inner.begin_image(spare)
    }

    fn write_image(&self, chunk: &[u8]) -> Result<(), Error> {
        self.inner.write_image(chunk)
    }

    fn finish_image(&self) -> Result<(), Error> {
        self.inner.finish_image()
    }

    fn abandon_image(&self) -> Result<(), Error> {
        self.inner.abandon_image()
    }

    fn empty_journal(&self, mark: &[u8; MARK_LEN]) -> Result<(), Error> {
        self.inner.empty_journal(mark)
    }

    fn keep_damaged(&self, most: usize) -> Result<(), Error> {
        self.inner.keep_damaged(most)
    }

    fn close(&self) {
        self.inner.close();
    }
}

/// A server on a database holding the device and `logs`.
async fn server_with(logs: Vec<Box<dyn BACnetObject>>) -> BACnetServer<TestTransport> {
    let identity = bacnet_objects::DeviceIdentity::new(100, 0).unwrap();
    let device = DeviceObject::new(DeviceConfig {
        identity: identity.clone().with_name("Durable-log-device"),
        ..DeviceConfig::default()
    })
    .unwrap();
    let mut db = ObjectDatabase::new();
    db.add(Box::new(device)).unwrap();
    for log in logs {
        db.add(log).unwrap();
    }
    let (transport, _sent) = recording_transport();
    let config = ServerConfig {
        device: identity,
        enable_event_enrollment: false,
        ..ServerConfig::default()
    };
    let server = BACnetServer::start(config, db, transport).await.unwrap();
    settle().await;
    server
}

/// A Trend Log on `files`, through a storage of its own.
fn trend_log_on(files: &MemoryLogFiles) -> Result<TrendLogObject, Error> {
    TrendLogObject::with_storage(
        1,
        "TL-1",
        50,
        Arc::new(MemoryLogStorage::new(files.clone())),
    )
}

/// Try `open` until it is taken, off the runtime; the bound only turns a
/// storage never let go of into a failure.
async fn opens_soon(files: &MemoryLogFiles) -> TrendLogObject {
    let files = files.clone();
    tokio::task::spawn_blocking(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match trend_log_on(&files) {
                Ok(log) => return log,
                Err(error) => assert!(
                    std::time::Instant::now() < deadline,
                    "the storage was never let go of: {error}"
                ),
            }
            std::thread::yield_now();
        }
    })
    .await
    .unwrap()
}

/// A guard on the database held for a moment as stop settles, as a read
/// in flight holds one, does not leave the storage taken: stop waits for
/// it, and the storage is free when stop returns.
#[tokio::test(start_paused = true)]
async fn a_guard_held_for_a_moment_at_stop_still_leaves_the_storage_free() {
    let files = MemoryLogFiles::new();
    let mut log = trend_log_on(&files).unwrap();
    log.add_record(record(1)).unwrap();
    let mut server = server_with(vec![Box::new(log)]).await;
    let reading = server.database().clone().read_owned().await;
    let reader = async move {
        // Well into stop, which finds the database held.
        settle().await;
        settle().await;
        drop(reading);
    };
    let (stopped, ()) = tokio::join!(server.stop(), reader);
    stopped.unwrap();
    let again = trend_log_on(&files).expect("the storage is free");
    assert_eq!(again.records().front(), Some(&record(1)));
}

/// A database the application holds for good bounds stop's wait: stop
/// returns after it, with the storage still taken; the logs let go once
/// the database is free.
#[tokio::test(start_paused = true)]
async fn a_database_held_for_good_bounds_stop_and_lets_go_when_free() {
    let files = MemoryLogFiles::new();
    let mut log = trend_log_on(&files).unwrap();
    log.add_record(record(1)).unwrap();
    let mut server = server_with(vec![Box::new(log)]).await;
    let held = server.database().clone().write_owned().await;
    let started = tokio::time::Instant::now();
    server.stop().await.unwrap();
    assert!(started.elapsed() >= super::durable_writes::RELEASE_GUARD_WAIT);
    assert!(started.elapsed() < super::durable_writes::RELEASE_GUARD_WAIT * 4);
    assert!(trend_log_on(&files).is_err(), "still taken");

    drop(held);
    let again = opens_soon(&files).await;
    assert_eq!(again.records().front(), Some(&record(1)));
}

/// Storage that hangs holds stop up, with the database guard let go:
/// while stop waits for a log's last synchronization, the database can be
/// taken. Once storage answers, stop returns with the storage free.
#[tokio::test(start_paused = true)]
async fn stop_waits_for_storage_off_the_database_guard() {
    let files = MemoryLogFiles::new();
    let storage = GatedStorage::on(&files);
    let mut log = TrendLogObject::with_storage(1, "TL-1", 50, storage.clone()).unwrap();
    log.add_record(record(1)).unwrap();
    let mut server = server_with(vec![Box::new(log)]).await;
    let db = server.database().clone();
    storage.shut(true);
    let watcher = async move {
        // The writer is in the synchronization stop asked for, and stays
        // there; the database is not held meanwhile.
        let waiting = storage.clone();
        tokio::task::spawn_blocking(move || waiting.wait_for_a_sync())
            .await
            .unwrap();
        for _ in 0..4 {
            settle().await;
            drop(
                db.try_write()
                    .expect("the database is free while storage hangs"),
            );
        }
        storage.shut(false);
    };
    let (stopped, ()) = tokio::join!(server.stop(), watcher);
    stopped.unwrap();
    let again = trend_log_on(&files).expect("the storage is free");
    assert_eq!(again.records().front(), Some(&record(1)));
}

/// `stop()` leaves each log's storage synchronized and let go of: a new
/// log opens the same files at once, while the stopped server and its
/// database are still held, and finds what the old one took. A log's
/// storage admits one opener, so a storage still held would refuse it.
#[tokio::test(start_paused = true)]
async fn stop_lets_go_of_each_logs_storage() {
    use bacnet_objects::event_log::EventLogObject;
    use bacnet_objects::trend::TrendLogMultipleObject;

    let files = [(); 3].map(|()| MemoryLogFiles::new());
    let storage = |index: usize| Arc::new(MemoryLogStorage::new(files[index].clone()));
    let mut trend = TrendLogObject::with_storage(1, "TL-1", 50, storage(0)).unwrap();
    trend.add_record(record(1)).unwrap();
    let multiple = TrendLogMultipleObject::with_storage(1, "TLM-1", 50, storage(1)).unwrap();
    let events = EventLogObject::with_storage(1, "EL-1", 50, storage(2)).unwrap();
    let identity = bacnet_objects::DeviceIdentity::new(100, 0).unwrap();
    let device = DeviceObject::new(DeviceConfig {
        identity: identity.clone().with_name("Durable-log-device"),
        ..DeviceConfig::default()
    })
    .unwrap();
    let mut db = ObjectDatabase::new();
    db.add(Box::new(device)).unwrap();
    db.add(Box::new(trend)).unwrap();
    db.add(Box::new(multiple)).unwrap();
    db.add(Box::new(events)).unwrap();
    let (transport, _sent) = recording_transport();
    let config = ServerConfig {
        device: identity,
        enable_event_enrollment: false,
        ..ServerConfig::default()
    };
    let mut server: BACnetServer<TestTransport> =
        BACnetServer::start(config, db, transport).await.unwrap();
    settle().await;
    // While the server runs, the files are its logs' alone.
    assert!(TrendLogObject::with_storage(1, "TL-1", 50, storage(0)).is_err());

    server.stop().await.unwrap();
    // The server, and through it the database and the old logs, live on.
    let held = server.database().clone();
    let again = TrendLogObject::with_storage(1, "TL-1", 50, storage(0)).unwrap();
    assert_eq!(again.records().front(), Some(&record(1)));
    TrendLogMultipleObject::with_storage(1, "TLM-1", 50, storage(1)).unwrap();
    EventLogObject::with_storage(1, "EL-1", 50, storage(2)).unwrap();
    drop(held);
}

/// The same for a guard taken after stop has settled the logs, held as
/// their saves land and for a moment more: stop's second pass finds the
/// database held and waits for it before the logs let go, and the
/// storage is free when stop returns.
#[tokio::test(start_paused = true)]
async fn a_guard_held_as_the_saves_land_still_leaves_the_storage_free() {
    let files = MemoryLogFiles::new();
    let storage = GatedStorage::on(&files);
    let mut log = TrendLogObject::with_storage(1, "TL-1", 50, storage.clone()).unwrap();
    log.add_record(record(1)).unwrap();
    let mut server = server_with(vec![Box::new(log)]).await;
    let db = server.database().clone();
    storage.shut(true);
    let reader = async move {
        let waiting = storage.clone();
        tokio::task::spawn_blocking(move || waiting.wait_for_a_sync())
            .await
            .unwrap();
        let reading = db.read_owned().await;
        storage.shut(false);
        drop(storage);
        // The paused clock moves only once stop has nothing to run: its
        // saves have landed and it waits for the database.
        tokio::time::sleep(Duration::from_secs(1)).await;
        drop(reading);
    };
    let (stopped, ()) = tokio::join!(server.stop(), reader);
    stopped.unwrap();
    let again = trend_log_on(&files).expect("the storage is free");
    assert_eq!(again.records().front(), Some(&record(1)));
}

/// A log whose storage fails, and cannot be written again by the time
/// the server stops, may hold less in storage than it served. Stop does all
/// it does, the storage is closed and free (though the test still holds
/// it), and stop then returns an error naming the log, once.
#[tokio::test(start_paused = true)]
async fn stop_reports_a_log_whose_last_save_failed() {
    let files = MemoryLogFiles::new();
    let storage = GatedStorage::on(&files);
    let mut log = TrendLogObject::with_storage(1, "TL-1", 50, storage.clone()).unwrap();
    // The first record is in storage before storage breaks: the log
    // synchronizes at every record, and the writer has come to that.
    log.set_commit_cadence(LogCommitCadence {
        records: 1,
        interval: Duration::from_secs(60),
    })
    .unwrap();
    log.add_record(record(1)).unwrap();
    storage.wait_for_a_sync();
    let oid = log.object_identifier();
    let mut server = server_with(vec![Box::new(log)]).await;
    storage.break_writes();
    server
        .database()
        .write()
        .await
        .get_mut(&oid)
        .unwrap()
        .log_buffer_mut()
        .unwrap()
        .add_trend_record(record(2))
        .unwrap();

    let Err(Error::Persistence(failed)) = server.stop().await else {
        panic!("stop says that storage may hold less than the log served");
    };
    let text = failed.to_string();
    assert!(text.contains(&oid.to_string()), "{text}");
    assert!(text.contains("last saves failed"), "{text}");
    // Told once: the server is stopped, and a second stop has no more
    // to say.
    server.stop().await.unwrap();

    let again = trend_log_on(&files).expect("the storage is free");
    assert_eq!(again.records().front(), Some(&record(1)));
    assert!(
        !again.records().contains(&record(2)),
        "it never reached storage"
    );
    drop(storage);
}

/// Only a log that holds storage brings stop's wait for a held database:
/// with a log that keeps its records in memory alone, stop does not wait
/// for a guard the application holds (a read guard here: stop waits
/// for a database it cannot look into, whatever is in it).
#[tokio::test(start_paused = true)]
async fn a_log_without_storage_does_not_make_stop_wait_for_the_database() {
    let log = TrendLogObject::new(1, "TL-1", 50).unwrap();
    let mut server = server_with(vec![Box::new(log)]).await;
    let held = server.database().clone().read_owned().await;
    let started = tokio::time::Instant::now();
    server.stop().await.unwrap();
    assert!(started.elapsed() < super::durable_writes::RELEASE_GUARD_WAIT);
    drop(held);

    // The same guard with a log that holds storage is waited for.
    let files = MemoryLogFiles::new();
    let mut server = server_with(vec![Box::new(trend_log_on(&files).unwrap())]).await;
    let held = server.database().clone().read_owned().await;
    let started = tokio::time::Instant::now();
    server.stop().await.unwrap();
    assert!(started.elapsed() >= super::durable_writes::RELEASE_GUARD_WAIT);
    drop(held);
}
