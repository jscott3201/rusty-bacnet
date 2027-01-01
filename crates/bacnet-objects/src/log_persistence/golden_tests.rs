//! The octets the three logs put in storage, pinned (#2921 part 2, PR
//! 5b): the images and journals here were written by the code before the
//! image family was drawn out of the writer, the start and the replay,
//! and the code now must write the same ones, octet for octet.
//!
//! Every run settles the writer after each step, so what is appended, what
//! is synchronized and when a checkpoint runs do not depend on how the
//! writer's thread is scheduled.
//!
//! The files of the small runs are fixtures in `fixtures/golden/`. The
//! long runs, whose files are large, are pinned by the length and CRC-32
//! of everything storage held after each step (the `.digest` fixtures).
//! A change that is meant to move the octets regenerates both: run this
//! module with `RB_WRITE_GOLDEN=1`, the test of the three logs' files
//! first, since the starts are run on its fixtures.

use std::sync::Arc;

use bacnet_types::constructed::{BACnetEventLogRecord, BACnetLogMultipleRecord, BACnetLogRecord};
use bacnet_types::enums::{ObjectType, PropertyIdentifier as P};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use super::journal_tests::{EVERY_RECORD, script};
use super::store::DurableLog;
use super::tests::{Counted, HandClock, event_record, multiple_record, settled, trend_record};
use super::*;
use crate::durable::crc32;
use crate::event_log::EventLogObject;
use crate::traits::{Clocks, Timed};
use crate::trend::{TrendLogMultipleObject, TrendLogObject};

/// One of the three logs, as the small run drives it.
trait Golden: DurableLog + Timed + Sized {
    const NAME: &'static str;
    fn open(storage: Arc<Counted>, buffer_size: u32) -> Self;
    fn every_record(&mut self);
    fn record(&mut self, hour: u8);
    fn threshold(&mut self, threshold: u32);
}

impl Golden for TrendLogObject {
    const NAME: &'static str = "trend_log";
    fn open(storage: Arc<Counted>, buffer_size: u32) -> Self {
        Self::with_storage(1, "TL-1", buffer_size, storage).unwrap()
    }
    fn every_record(&mut self) {
        self.set_commit_cadence(EVERY_RECORD).unwrap();
    }
    fn record(&mut self, hour: u8) {
        let _ = self.add_record(trend_record(hour));
    }
    fn threshold(&mut self, threshold: u32) {
        self.set_notification_threshold(threshold);
    }
}

impl Golden for EventLogObject {
    const NAME: &'static str = "event_log";
    fn open(storage: Arc<Counted>, buffer_size: u32) -> Self {
        Self::with_storage(1, "EL-1", buffer_size, storage).unwrap()
    }
    fn every_record(&mut self) {
        self.set_commit_cadence(EVERY_RECORD).unwrap();
    }
    fn record(&mut self, hour: u8) {
        let _ = self.add_record(event_record(hour));
    }
    fn threshold(&mut self, threshold: u32) {
        self.set_notification_threshold(threshold);
    }
}

impl Golden for TrendLogMultipleObject {
    const NAME: &'static str = "trend_log_multiple";
    fn open(storage: Arc<Counted>, buffer_size: u32) -> Self {
        Self::with_storage(1, "TLM-1", buffer_size, storage).unwrap()
    }
    fn every_record(&mut self) {
        self.set_commit_cadence(EVERY_RECORD).unwrap();
    }
    fn record(&mut self, hour: u8) {
        let _ = self.add_record(multiple_record(hour));
    }
    fn threshold(&mut self, threshold: u32) {
        self.set_notification_threshold(threshold);
    }
}

/// A log of four records on `storage` with a clock, synchronizing at
/// every record.
fn opened<L: Golden>(storage: &Arc<Counted>) -> L {
    sized(storage, 4)
}

/// The same with a Buffer_Size of `buffer_size`.
fn sized<L: Golden>(storage: &Arc<Counted>, buffer_size: u32) -> L {
    let mut log = L::open(storage.clone(), buffer_size);
    log.every_record();
    log.bind_clocks(&Clocks {
        clock: Some(HandClock::at(10)),
        ..Clocks::default()
    });
    // A log that was restarted owes an interruption record. It goes in
    // now, and the writer takes it before anything else is queued: left
    // to the first record, the two hand-overs would be one transaction
    // or two by how the writer's thread was scheduled.
    log.settle_interruption(None);
    settled(&mut log);
    log
}

/// The small run: records, settings of both kinds, a purge, a stop and
/// start by a peer's write, a restart (which owes an interruption
/// record), and records past the buffer's size. Returns the files as
/// that left them, and as a restart with a smaller Buffer_Size and one
/// more record then left them: that start writes an image of the records
/// kept.
fn small_run<L: Golden>() -> [MemoryLogFiles; 2] {
    let storage = Counted::new();
    let mut log = opened::<L>(&storage);
    let write = |log: &mut L, property, value| {
        let _ = log.write_property(property, None, value, None);
        settled(log);
    };
    for hour in 1..=2 {
        log.record(hour);
        settled(&mut log);
    }
    write(&mut log, P::NOTIFICATION_CLASS, PropertyValue::Unsigned(9));
    log.threshold(2);
    log.record(3);
    settled(&mut log);
    write(&mut log, P::RECORD_COUNT, PropertyValue::Unsigned(0));
    log.record(4);
    settled(&mut log);
    write(&mut log, P::ENABLE, PropertyValue::Boolean(false));
    write(&mut log, P::ENABLE, PropertyValue::Boolean(true));
    log.record(5);
    settled(&mut log);
    drop(log);
    let mut log = opened::<L>(&storage);
    for hour in 6..=11 {
        log.record(hour);
        settled(&mut log);
    }
    drop(log);
    let journaled = storage.files.detached();
    let mut log = sized::<L>(&storage, 3);
    log.record(12);
    settled(&mut log);
    drop(log);
    [journaled, storage.files.detached()]
}

/// The directory the fixtures are kept in, for a run that writes them.
fn golden_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/log_persistence/fixtures/golden")
}

fn writing() -> bool {
    std::env::var_os("RB_WRITE_GOLDEN").is_some()
}

/// The three parts of `files`, each `None` when storage holds none.
fn parts(files: &MemoryLogFiles) -> [(&'static str, Option<Vec<u8>>); 3] {
    [
        ("slot0", files.slot(0)),
        ("slot1", files.slot(1)),
        ("journal", files.journal()),
    ]
}

/// Hold `files` to the fixtures named `name`, or write them. A part with
/// no fixture holds nothing.
fn check_files(name: &str, files: &MemoryLogFiles, fixtures: [&[u8]; 3]) {
    for ((part, octets), fixture) in parts(files).into_iter().zip(fixtures) {
        let octets = octets.unwrap_or_default();
        if writing() {
            if !octets.is_empty() {
                std::fs::create_dir_all(golden_dir()).unwrap();
                std::fs::write(golden_dir().join(format!("{name}.{part}")), &octets).unwrap();
            }
            continue;
        }
        assert!(
            octets == fixture,
            "{name}.{part}: {} octets written, the fixture holds {}; the first difference is at \
             octet {:?}",
            octets.len(),
            fixture.len(),
            octets.iter().zip(fixture).position(|(a, b)| a != b)
        );
    }
}

/// The fixtures of a run: slot 0, slot 1 and the journal. The first
/// form is a run that left slot 1 empty.
macro_rules! fixtures {
    ($name:literal) => {
        [
            include_bytes!(concat!("fixtures/golden/", $name, ".slot0")).as_slice(),
            &[],
            include_bytes!(concat!("fixtures/golden/", $name, ".journal")).as_slice(),
        ]
    };
    ($name:literal, resized) => {
        [
            include_bytes!(concat!("fixtures/golden/", $name, ".resized.slot0")).as_slice(),
            include_bytes!(concat!("fixtures/golden/", $name, ".resized.slot1")).as_slice(),
            include_bytes!(concat!("fixtures/golden/", $name, ".resized.journal")).as_slice(),
        ]
    };
}

/// Each log's small run leaves the files the code before the image
/// family left: both images and the journal, octet for octet.
#[test]
fn the_three_logs_write_the_octets_they_wrote_before_the_image_family() {
    fn check<L: Golden>(journaled: [&[u8]; 3], resized: [&[u8]; 3]) {
        let [first, second] = small_run::<L>();
        check_files(L::NAME, &first, journaled);
        check_files(&format!("{}.resized", L::NAME), &second, resized);
    }
    check::<TrendLogObject>(fixtures!("trend_log"), fixtures!("trend_log", resized));
    check::<EventLogObject>(fixtures!("event_log"), fixtures!("event_log", resized));
    check::<TrendLogMultipleObject>(
        fixtures!("trend_log_multiple"),
        fixtures!("trend_log_multiple", resized),
    );
}

/// Everything storage holds, folded into what a digest is taken of: each
/// slot, the journal and each damaged copy, with its length.
fn fold(all: &mut Vec<u8>, files: &MemoryLogFiles) {
    for (_, octets) in parts(files) {
        let octets = octets.unwrap_or_default();
        all.extend_from_slice(&(octets.len() as u64).to_be_bytes());
        all.extend_from_slice(&octets);
    }
    for (number, octets) in files.damaged() {
        all.extend_from_slice(&number.to_be_bytes());
        all.extend_from_slice(&(octets.len() as u64).to_be_bytes());
        all.extend_from_slice(&octets);
    }
}

/// Hold what was folded to its pinned digest (its length and CRC-32, as
/// the fixture `<what>.digest` holds them), or write that fixture.
fn check_digest(what: &str, all: &[u8], pinned: &str) {
    let digest = format!("{} {:08x}\n", all.len(), crc32(all));
    if writing() {
        std::fs::write(golden_dir().join(format!("{what}.digest")), digest).unwrap();
        return;
    }
    assert_eq!(digest, pinned, "{what}: octets and CRC-32 of every state");
}

macro_rules! digest {
    ($what:literal) => {
        include_str!(concat!("fixtures/golden/", $what, ".digest"))
    };
}

/// The long run of the power-loss tests, through appends, markers, a
/// purge, settings and two checkpoints: storage holds, after every step,
/// what it held before the image family.
#[test]
fn a_run_through_checkpoints_writes_the_octets_it_wrote_before_the_image_family() {
    let storage = Counted::new();
    let mut log = opened::<TrendLogObject>(&storage);
    let mut all = Vec::new();
    fold(&mut all, &storage.files);
    for op in script() {
        op.apply(&mut log);
        settled(&mut log);
        fold(&mut all, &storage.files);
    }
    assert!(storage.images() >= 3, "the run crosses two checkpoints");
    drop(log);
    fold(&mut all, &storage.files);
    check_digest("checkpoints", &all, digest!("checkpoints"));
}

fn files_of(fixtures: [&[u8]; 3]) -> MemoryLogFiles {
    let files = MemoryLogFiles::new();
    let [slot0, slot1, journal] = fixtures.map(|part| (!part.is_empty()).then(|| part.to_vec()));
    files.set_slot(0, slot0);
    files.set_slot(1, slot1);
    files.set_journal(journal);
    files
}

/// Start a Trend Log on `files`, have it take one record, and stop it;
/// fold what storage held after the start and after the stop.
fn start_on(files: &MemoryLogFiles, all: &mut Vec<u8>) {
    let storage = Counted::on(files);
    let mut log = opened::<TrendLogObject>(&storage);
    settled(&mut log);
    fold(all, files);
    log.record(20);
    settled(&mut log);
    drop(log);
    fold(all, files);
}

/// What a start does to storage is pinned too: a sound journal, a torn
/// tail cut off, a hole cut and answered by an image, damage with its
/// copy and image, a journal lost beside its image, and a first open on
/// each image 0.16 wrote.
#[test]
fn a_start_writes_the_octets_it_wrote_before_the_image_family() {
    let sound = fixtures!("trend_log");
    let journal = sound[2];
    let transactions: Vec<(usize, usize)> =
        crate::snapshot::journal::transactions_after(journal, 0)
            .map(|transaction| (transaction.offset(), transaction.encoded_len()))
            .collect();
    assert!(transactions.len() >= 6, "{transactions:?}");
    let with_journal = |journal: Vec<u8>| {
        let files = files_of(sound);
        files.set_journal(Some(journal));
        files
    };
    let mut all = Vec::new();

    start_on(&files_of(sound), &mut all);
    // A torn tail: the last transaction is three octets short.
    start_on(
        &with_journal(journal[..journal.len() - 3].to_vec()),
        &mut all,
    );
    // A hole: the last transaction but one fails its checksum, and no
    // marker follows it whole.
    let mut hole = journal.to_vec();
    let (offset, length) = transactions[transactions.len() - 2];
    hole[offset + length - 1] ^= 0x55;
    let files = with_journal(hole);
    start_on(&files, &mut all);
    // Damage: the second transaction fails its checksum, with markers
    // after it.
    let mut damaged = journal.to_vec();
    let (offset, length) = transactions[1];
    damaged[offset + length - 1] ^= 0x55;
    let files = with_journal(damaged);
    start_on(&files, &mut all);
    assert_eq!(files.damaged().len(), 1, "damage keeps a copy");
    // A journal lost beside its image.
    start_on(&with_journal(Vec::new()), &mut all);
    for old in [
        include_bytes!("fixtures/trend_log.0_16.slot").as_slice(),
        include_bytes!("fixtures/trend_log_v1.0_16.slot"),
        include_bytes!("fixtures/described_trend_log.0_16.slot"),
    ] {
        let files = MemoryLogFiles::new();
        files.set_slot(1, Some(old.to_vec()));
        start_on(&files, &mut all);
    }
    check_digest("starts", &all, digest!("starts"));
}

/// A storage call that fails, and the image from memory that answers
/// it: the failed append, the records the log took meanwhile, the image
/// and the appends after it. Pinned by the code before the Audit Log's
/// family (#2921 part 2, PR 5c), as the two runs after this one are.
#[test]
fn a_failed_call_and_its_image_from_memory_write_the_octets_they_wrote_before() {
    fn run<L: Golden>(all: &mut Vec<u8>) {
        let storage = Counted::new();
        let mut log = opened::<L>(&storage);
        for hour in 1..=2 {
            log.record(hour);
            settled(&mut log);
        }
        fold(all, &storage.files);
        storage.fail_next();
        for hour in 3..=6 {
            log.record(hour);
            settled(&mut log);
            fold(all, &storage.files);
        }
        assert_eq!(
            storage.images(),
            2,
            "the first image and the one from memory"
        );
        drop(log);
        fold(all, &storage.files);
    }
    let mut all = Vec::new();
    run::<TrendLogObject>(&mut all);
    run::<EventLogObject>(&mut all);
    run::<TrendLogMultipleObject>(&mut all);
    check_digest("resync", &all, digest!("resync"));
}

/// A start on a journal whose transactions the image already holds: a
/// checkpoint's image and mark reached storage and the cut behind them
/// did not. The journal is emptied before the first append, whole or
/// with a torn tail.
#[test]
fn a_start_on_a_journal_its_image_holds_writes_the_octets_it_wrote_before() {
    use crate::snapshot::journal::{MARK_OFFSET, Mark};

    fn folded<L: Golden, R: codec::SnapshotRecord>(
        kind: ObjectType,
        fixtures: [&[u8]; 3],
        all: &mut Vec<u8>,
    ) {
        let object = ObjectIdentifier::new(kind, 1).unwrap();
        // The image a checkpoint of the fixture's journal writes.
        let found = super::tests::recovered::<R>(&files_of(fixtures), object).unwrap();
        let mut image = found.snapshot.expect("an image");
        image.generation = found.last_number;
        let mark = Mark {
            generation: image.generation,
            total_record_count: u64::from(image.total_record_count),
        }
        .encode()
        .unwrap();
        let mut journal = fixtures[2].to_vec();
        journal[MARK_OFFSET..][..mark.len()].copy_from_slice(&mark);
        for torn in [0, 3] {
            let files = files_of(fixtures);
            files.set_slot(1, Some(codec::encode(&image).unwrap()));
            files.set_journal(Some(journal[..journal.len() - torn].to_vec()));
            let storage = Counted::on(&files);
            let mut log = opened::<L>(&storage);
            settled(&mut log);
            fold(all, &files);
            assert_eq!(storage.images(), 0, "nothing to write but the mark");
            log.record(20);
            settled(&mut log);
            drop(log);
            fold(all, &files);
        }
    }
    let mut all = Vec::new();
    folded::<TrendLogObject, BACnetLogRecord>(
        ObjectType::TREND_LOG,
        fixtures!("trend_log"),
        &mut all,
    );
    folded::<EventLogObject, BACnetEventLogRecord>(
        ObjectType::EVENT_LOG,
        fixtures!("event_log"),
        &mut all,
    );
    folded::<TrendLogMultipleObject, BACnetLogMultipleRecord>(
        ObjectType::TREND_LOG_MULTIPLE,
        fixtures!("trend_log_multiple"),
        &mut all,
    );
    check_digest("folded", &all, digest!("folded"));
}

/// The other two families' 0.16 images, upgraded.
#[test]
fn the_other_logs_upgrade_to_the_octets_they_did_before_the_image_family() {
    fn upgraded<L: Golden>(old: &[u8], all: &mut Vec<u8>) {
        let files = MemoryLogFiles::new();
        files.set_slot(1, Some(old.to_vec()));
        let storage = Counted::on(&files);
        let mut log = opened::<L>(&storage);
        log.record(20);
        settled(&mut log);
        drop(log);
        fold(all, &files);
    }
    let mut all = Vec::new();
    upgraded::<EventLogObject>(include_bytes!("fixtures/event_log.0_16.slot"), &mut all);
    upgraded::<TrendLogMultipleObject>(
        include_bytes!("fixtures/trend_log_multiple.0_16.slot"),
        &mut all,
    );
    check_digest("upgrades", &all, digest!("upgrades"));
}

/// The record families the golden files hold, named so a reader of the
/// fixtures knows what decodes them.
#[test]
fn the_golden_files_load_as_their_logs() {
    fn loads<R: codec::SnapshotRecord>(kind: ObjectType, fixtures: [&[u8]; 3]) {
        let object = ObjectIdentifier::new(kind, 1).unwrap();
        let found = super::tests::recovered::<R>(&files_of(fixtures), object).unwrap();
        assert_eq!(found.finding, super::store::replay::Finding::Sound);
        assert!(found.snapshot.is_some());
    }
    loads::<BACnetLogRecord>(ObjectType::TREND_LOG, fixtures!("trend_log"));
    loads::<BACnetLogRecord>(ObjectType::TREND_LOG, fixtures!("trend_log", resized));
    loads::<BACnetEventLogRecord>(ObjectType::EVENT_LOG, fixtures!("event_log"));
    loads::<BACnetEventLogRecord>(ObjectType::EVENT_LOG, fixtures!("event_log", resized));
    loads::<BACnetLogMultipleRecord>(
        ObjectType::TREND_LOG_MULTIPLE,
        fixtures!("trend_log_multiple"),
    );
    loads::<BACnetLogMultipleRecord>(
        ObjectType::TREND_LOG_MULTIPLE,
        fixtures!("trend_log_multiple", resized),
    );
}
