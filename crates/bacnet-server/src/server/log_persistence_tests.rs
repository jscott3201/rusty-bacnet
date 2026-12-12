//! A durable Trend Log under the running server (#1541, #2921): the
//! once-a-second operation pass synchronizes its journal when the interval
//! runs out, and `stop()` synchronizes it once more and waits for that.

use super::*;
use crate::server::cov_notifications_tests::recording_transport;
use crate::server::requests::log_reporting_durable_tests::HeldLogStorage;
use crate::server::test_transport::TestTransport;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_objects::log_persistence::LogCommitCadence;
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

/// `stop()` leaves each log's storage synchronized and let go of: a new
/// log opens the same files at once, while the stopped server and its
/// database are still held, and finds what the old one took. A log's
/// storage admits one opener, so a storage still held would refuse it.
#[tokio::test(start_paused = true)]
async fn stop_lets_go_of_each_logs_storage() {
    use bacnet_objects::event_log::EventLogObject;
    use bacnet_objects::log_persistence::{MemoryLogFiles, MemoryLogStorage};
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
