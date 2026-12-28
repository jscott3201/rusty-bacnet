//! Where the values of a ReadPropertyMultiple answer live (#2944): a read's
//! rows are slices of the answer the client received, with no copy, and
//! what the hub keeps past the read is copied out of it, so a value it
//! holds doesn't keep the whole answer's buffer alive; a ReadProperty value
//! keeps the buffer the client gave it, with no copy there either. The
//! lab's link keeps each answer it hands the client ([`Quirks::rpm_acks`]),
//! so a test knows where those buffers lie.
//!
//! [`Quirks::rpm_acks`]: super::test_lab::Quirks::rpm_acks

use std::ops::Range;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::PropertyIdentifier;
use bytes::Bytes;

use super::Via;
use super::hub::{Source, WatchOptions};
use super::jobs::kept;
use super::test_lab::{LAB, Lab, ai, lab_at, object, settle};
use crate::client::batch::{self, BatchRow, Cut};
use crate::client::{ReadVia, Wanted};
use crate::format::RawRow;

const WANTED: [PropertyIdentifier; 2] = [
    PropertyIdentifier::PRESENT_VALUE,
    PropertyIdentifier::OBJECT_NAME,
];

/// The lab, its link keeping every RPM answer from now on.
async fn lab() -> Lab {
    let lab = Lab::start(WatchOptions::default()).await;
    *lab.quirks.rpm_acks.lock().unwrap() = Some(Vec::new());
    lab
}

/// Where the RPM answers the link handed the client lie.
fn received(lab: &Lab) -> Vec<Range<usize>> {
    let acks = lab.quirks.rpm_acks.lock().unwrap();
    acks.iter()
        .flatten()
        .map(|ack| {
            let start = ack.as_ptr() as usize;
            start..start + ack.len()
        })
        .collect()
}

/// Whether `value` lies within one of `answers`.
fn inside(answers: &[Range<usize>], value: &[u8]) -> bool {
    let start = value.as_ptr() as usize;
    answers
        .iter()
        .any(|answer| answer.contains(&start) && start + value.len() <= answer.end)
}

/// The values among `rows`, at least one, so a check over them can't pass
/// on none.
fn values(rows: &[RawRow]) -> Vec<&Bytes> {
    let values: Vec<&Bytes> = rows.iter().filter_map(|(_, v)| v.as_ref().ok()).collect();
    assert!(!values.is_empty(), "no values among {rows:?}");
    values
}

/// A read's rows, by one RPM for an object ([`Reader::properties`]) or in
/// batches ([`batch::read`], the hub's polls and `read_many`), are slices
/// of the answer the client received.
///
/// [`Reader::properties`]: crate::client::Reader::properties
#[tokio::test(start_paused = true)]
async fn read_rows_are_slices_of_the_answer() {
    let lab = lab().await;
    let mut reader = lab.client.reader(&lab_at(), Some(LAB));
    let (rows, via) = reader
        .properties(ai(1), Wanted::List(&WANTED))
        .await
        .unwrap();
    assert_eq!(via, ReadVia::Rpm);
    let answers = received(&lab);
    assert_eq!(answers.len(), 1, "one RPM");
    for value in values(&rows) {
        assert!(inside(&answers, value), "{value:?} was copied");
    }

    let wanted: Vec<_> = WANTED.iter().map(|property| (*property, None)).collect();
    let rows: Vec<BatchRow<u32>> = (1..=2)
        .map(|instance| BatchRow {
            key: instance,
            object: ai(instance),
            wanted: wanted.clone(),
            one_by_one: wanted.len(),
            origin: None,
            cut: Cut::No,
        })
        .collect();
    let client = &lab.client;
    let read = batch::read(client.low_level(), client.limits(), &lab_at(), &rows, true)
        .await
        .unwrap();
    assert_eq!(read.via(), Some(ReadVia::Rpm));
    let answers = received(&lab);
    assert_eq!(answers.len(), 2, "one more RPM, for both rows");
    assert_eq!(read.rows.len(), 2);
    for (key, rows) in &read.rows {
        let rows = rows.as_ref().unwrap();
        for value in values(rows) {
            assert!(inside(&answers, value), "row {key}: {value:?} was copied");
        }
    }
    lab.stop().await;
}

/// What the hub keeps (a polled point's snapshot rows, and the samples of
/// its first read and its polls) is its own copy, not a slice of the RPM
/// answer it came in; a plain read beside it still gets slices, so the
/// link does see the client's buffers.
#[tokio::test(start_paused = true)]
async fn the_hub_keeps_copies_of_the_answer_s_values() {
    let lab = lab().await;
    // Refused, so the point is polled: its values come by RPM, a first
    // read and then the polls.
    lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    let mut samples = lease.samples();
    settle().await;
    tokio::time::sleep(Duration::from_secs(11)).await;
    let snapshot = lease.snapshot();
    assert_eq!(snapshot.source, Some(Source::Poll), "{snapshot:?}");
    assert_eq!(snapshot.polls, 1, "{snapshot:?}");

    let mut reader = lab.client.reader(&lab_at(), Some(LAB));
    let (read, _) = reader
        .properties(ai(1), Wanted::List(&WANTED))
        .await
        .unwrap();
    let answers = received(&lab);
    assert_eq!(answers.len(), 3, "the first read, one poll and the read");
    for value in values(&read) {
        assert!(inside(&answers, value), "the read's {value:?} was copied");
    }

    for value in values(&snapshot.rows) {
        assert!(!inside(&answers, value), "the snapshot keeps {value:?}");
    }
    let mut vias = Vec::new();
    while let Some(sample) = samples.try_next() {
        for value in values(sample.values.as_ref().unwrap()) {
            let via = sample.via;
            assert!(!inside(&answers, value), "a {via:?} sample keeps {value:?}");
        }
        vias.push(sample.via);
    }
    assert_eq!(vias, [Via::First, Via::Poll]);
    drop(lease);
    lab.stop().await;
}

/// What the hub keeps of a read ([`kept`], on its first reads and polls):
/// a ReadProperty value, from a device that refuses RPM, in the buffer the
/// client gave it, with no copy; an RPM answer's values copied out of it.
#[tokio::test(start_paused = true)]
async fn the_hub_keeps_a_read_property_value_s_own_buffer() {
    let lab = lab().await;
    let mut reader = lab.client.reader(&lab_at(), Some(LAB));
    let (rows, via) = reader
        .properties(ai(1), Wanted::List(&WANTED))
        .await
        .unwrap();
    assert_eq!(via, ReadVia::Rpm);
    let answers = received(&lab);
    let rows = kept(rows);
    for value in values(&rows) {
        assert!(
            !inside(&answers, value),
            "the hub keeps the answer's {value:?}"
        );
    }

    lab.quirks.refuse_rpm.store(true, Ordering::Relaxed);
    let mut reader = lab.client.reader(&lab_at(), Some(LAB));
    let (rows, via) = reader
        .properties(ai(1), Wanted::List(&WANTED))
        .await
        .unwrap();
    assert_eq!(via, ReadVia::Rp);
    let read: Vec<*const u8> = values(&rows).iter().map(|v| v.as_ptr()).collect();
    let rows = kept(rows);
    let held: Vec<*const u8> = values(&rows).iter().map(|v| v.as_ptr()).collect();
    assert_eq!(held, read, "the hub copied a ReadProperty value");
    lab.stop().await;
}
