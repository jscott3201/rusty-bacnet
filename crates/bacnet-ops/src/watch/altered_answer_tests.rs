//! Polls of a device whose ReadPropertyMultiple answers leave results or
//! elements out, or send them in another order than asked (#3158): no
//! point takes another's value, a point whose own is left out never shows
//! an old one as just read, and the question of which device answers and
//! the watch of a Device object keep to their own results.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_encoding::primitives::encode_property_value;
use bacnet_services::rpm::ReadAccessResult;
use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::{Bytes, BytesMut};
use tokio::time::Instant;

use super::hub::*;
use super::test_lab::altered::Alter;
use super::test_lab::{LAB, Lab, RP, RPM, ai, lab_at, object, oid, settle};
use super::{Point, Watched, Why};
use crate::format::{PropertyError, RawRow};

const PV: PropertyIdentifier = PropertyIdentifier::PRESENT_VALUE;
const FLAGS: PropertyIdentifier = PropertyIdentifier::STATUS_FLAGS;
const ARRAY: PropertyIdentifier = PropertyIdentifier::PRIORITY_ARRAY;
const ID: PropertyIdentifier = PropertyIdentifier::OBJECT_IDENTIFIER;

/// Just past the hub's next poll.
const A_POLL: Duration = Duration::from_secs(11);

fn bv() -> ObjectIdentifier {
    oid(ObjectType::BINARY_VALUE, 1)
}

fn device() -> ObjectIdentifier {
    oid(ObjectType::DEVICE, LAB)
}

/// A watch of `property` of `watched`, or of its element `index`.
fn property(watched: ObjectIdentifier, property: PropertyIdentifier, index: Option<u32>) -> Point {
    Point {
        watched: Watched::Property { property, index },
        ..object(watched)
    }
}

fn encoded(value: &PropertyValue) -> Bytes {
    let mut buf = BytesMut::new();
    encode_property_value(&mut buf, value).unwrap();
    buf.freeze()
}

/// BV 1's element of its Priority_Array: active or inactive.
fn state(active: bool) -> Result<Bytes, PropertyError> {
    Ok(encoded(&PropertyValue::Enumerated(u32::from(active))))
}

/// Command BV 1 at priorities 8 and 9, as a client would.
async fn command(lab: &Lab, eighth: bool, ninth: bool) {
    for (priority, active) in [(8, eighth), (9, ninth)] {
        let value = state(active).unwrap().to_vec();
        let low = lab.client.low_level();
        low.write_property(&[2u8][..], bv(), PV, None, value, Some(priority))
            .await
            .unwrap();
    }
}

/// The row of `property` in `snapshot`.
fn row(snapshot: &Snapshot, property: PropertyIdentifier) -> Result<Bytes, PropertyError> {
    let found = snapshot.rows.iter().find(|(p, _): &&RawRow| *p == property);
    found.expect("a row of the property").1.clone()
}

fn alter(lab: &Lab, alter: Alter) {
    *lab.quirks.alter_rpm.lock().unwrap() = Some(alter);
}

/// The place of the result holding element `index`.
fn holding(results: &[ReadAccessResult], index: u32) -> usize {
    let holds = |result: &ReadAccessResult| {
        let mut elements = result.list_of_results.iter();
        elements.any(|element| element.property_array_index == Some(index))
    };
    results
        .iter()
        .position(holds)
        .expect("the element's result")
}

/// A lab without COV and a point polled on each of elements 8 and 9 of BV
/// 1's Priority_Array, which read active and inactive, then change places
/// before the poll `altered` changes the answer of. That poll is one
/// request, and leaves the device's RPM as it was.
async fn two_elements(altered: Alter) -> [Snapshot; 2] {
    let lab = Lab::start(WatchOptions::default()).await;
    lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
    command(&lab, true, false).await;
    let leases = [8, 9].map(|index| {
        let point = property(bv(), ARRAY, Some(index));
        lab.hub.watch(point).unwrap()
    });
    settle().await;
    let first = leases.each_ref().map(|lease| row(&lease.snapshot(), ARRAY));
    assert_eq!(first, [state(true), state(false)], "the first reads");
    command(&lab, false, true).await;
    alter(&lab, altered);
    let from = Instant::now();
    tokio::time::sleep(A_POLL).await;
    assert_eq!((lab.sent(RPM, from), lab.sent(RP, from)), (1, 0));
    assert!(!lab.client.refused_rpm(&lab_at()));
    let snapshots = leases.each_ref().map(Lease::snapshot);
    drop(leases);
    lab.stop().await;
    snapshots
}

fn assert_live(snapshot: &Snapshot, value: Result<Bytes, PropertyError>) {
    assert_eq!((snapshot.state, snapshot.polls), (Phase::Live, 1));
    assert_eq!(row(snapshot, ARRAY), value, "{snapshot:?}");
}

/// A result left out, or sent with no element in it: the point it was for
/// has failed, its device's answer missing it, and the other has its own
/// value.
#[tokio::test(start_paused = true)]
async fn a_polled_element_left_out_fails_its_point_alone() {
    let left_out: [Alter; 2] = [
        |results| drop(results.remove(holding(results, 8))),
        |results| {
            let at = holding(results, 8);
            results[at].list_of_results.clear();
        },
    ];
    for altered in left_out {
        let [eighth, ninth] = two_elements(altered).await;
        assert_eq!((eighth.state, eighth.polls), (Phase::Failed, 0));
        assert_eq!(eighth.note.as_deref(), Some(MISSING));
        assert_live(&ninth, state(true));
    }
}

#[tokio::test(start_paused = true)]
async fn polled_elements_in_the_other_order_keep_their_own_values() {
    let [eighth, ninth] = two_elements(|results| {
        let (eighth, ninth) = (holding(results, 8), holding(results, 9));
        results.swap(eighth, ninth);
    })
    .await;
    assert_live(&eighth, state(false));
    assert_live(&ninth, state(true));
}

/// Without their indexes neither point's value can be told, so neither
/// shows one, its old one included.
#[tokio::test(start_paused = true)]
async fn polled_elements_without_their_indexes_fail_their_points() {
    let read = two_elements(|results| {
        for element in results.iter_mut().flat_map(|r| &mut r.list_of_results) {
            element.property_array_index = None;
        }
    })
    .await;
    for snapshot in read {
        assert_eq!((snapshot.state, snapshot.polls), (Phase::Failed, 0));
        assert_eq!(snapshot.note.as_deref(), Some(MISSING));
    }
}

/// A point that reads its Status_Flags too, polled: what the answer leaves
/// out of the two has no value, the one it holds its own.
#[tokio::test(start_paused = true)]
async fn what_a_poll_leaves_out_beside_the_flags_has_no_value() {
    let without: [(PropertyIdentifier, Alter); 2] = [
        (ARRAY, |results| leave_out(results, ARRAY)),
        (FLAGS, |results| leave_out(results, FLAGS)),
    ];
    for (left_out, altered) in without {
        let options = WatchOptions {
            reads: Reads {
                property_flags: true,
                ..Reads::points()
            },
            ..WatchOptions::default()
        };
        let lab = Lab::start(options).await;
        lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
        command(&lab, true, false).await;
        let lease = lab.hub.watch(property(bv(), ARRAY, Some(8))).unwrap();
        settle().await;
        tokio::time::sleep(A_POLL).await;
        let whole = lease.snapshot();
        assert_live(&whole, state(true));
        assert!(row(&whole, FLAGS).is_ok(), "{whole:?}");
        alter(&lab, altered);
        tokio::time::sleep(A_POLL).await;
        let snapshot = lease.snapshot();
        assert_eq!((snapshot.state, snapshot.polls), (Phase::Live, 2));
        for property in [ARRAY, FLAGS] {
            let expected = match property == left_out {
                true => Err(PropertyError::NoValue),
                false => row(&whole, property),
            };
            assert_eq!(row(&snapshot, property), expected, "{property:?}");
        }
        drop(lease);
        lab.stop().await;
    }
}

/// Take every element of `property` out of `results`.
fn leave_out(results: &mut [ReadAccessResult], property: PropertyIdentifier) {
    for result in results {
        let elements = &mut result.list_of_results;
        elements.retain(|element| element.property_identifier != property);
    }
}

/// A subscribed point's check read: without the watched value it is only
/// counted, what the device notified standing; without the Status_Flags it
/// is the value it holds, and those have none.
#[tokio::test(start_paused = true)]
async fn a_check_read_that_leaves_the_value_out_is_only_counted() {
    let options = WatchOptions {
        check_every: Some(Duration::from_secs(30)),
        ..WatchOptions::default()
    };
    let lab = Lab::start(options).await;
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    settle().await;
    let before = lease.snapshot();
    assert_eq!(before.source, Some(Source::Cov), "{before:?}");
    assert!(row(&before, FLAGS).is_ok());
    alter(&lab, |results| leave_out(results, PV));
    tokio::time::sleep(Duration::from_secs(41)).await;
    let snapshot = lease.snapshot();
    assert_eq!((snapshot.checks, snapshot.check_failures), (0, 1));
    assert_eq!(
        (snapshot.source, snapshot.state),
        (before.source, Phase::Live)
    );
    assert_eq!(snapshot.updated, before.updated, "nothing was read");
    assert_eq!(row(&snapshot, PV), row(&before, PV));
    alter(&lab, |results| leave_out(results, FLAGS));
    tokio::time::sleep(Duration::from_secs(41)).await;
    let snapshot = lease.snapshot();
    assert_eq!((snapshot.checks, snapshot.silences), (1, 0));
    assert_eq!(row(&snapshot, PV), row(&before, PV));
    assert_eq!(row(&snapshot, FLAGS), Err(PropertyError::NoValue));
    drop(lease);
    settle().await;
    lab.stop().await;
}

/// A point started again (its device's subscription table was full) whose
/// first read leaves the watched value out: the value it had before isn't
/// shown as the one just read.
#[tokio::test(start_paused = true)]
async fn a_later_start_that_leaves_the_value_out_keeps_no_old_one() {
    let options = WatchOptions {
        poll_every: Duration::from_secs(60),
        retry_cov: Backoff::fixed(Duration::from_secs(30)),
        ..WatchOptions::default()
    };
    let lab = Lab::start(options).await;
    lab.quirks.full_cov.store(1, Ordering::Relaxed);
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    settle().await;
    let before = lease.snapshot();
    assert!(matches!(before.why, Some(Why::Full(_))), "{before:?}");
    assert!(row(&before, PV).is_ok());
    lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
    alter(&lab, |results| leave_out(results, PV));
    tokio::time::sleep(Duration::from_secs(31)).await;
    let snapshot = lease.snapshot();
    assert!(
        snapshot.updated > before.updated,
        "read again: {snapshot:?}"
    );
    assert_eq!((snapshot.via, snapshot.polls), (Some(super::Via::First), 0));
    assert_eq!(row(&snapshot, PV), Err(PropertyError::NoValue));
    assert_eq!(row(&snapshot, FLAGS), row(&before, FLAGS));
    drop(lease);
    lab.stop().await;
}

/// The question of which device answers left out of a poll, or its result
/// sent with nothing in it: it isn't put to the device again, and the
/// points keep their values.
#[tokio::test(start_paused = true)]
async fn a_poll_without_the_device_s_name_reads_its_points() {
    let without: [Alter; 2] = [
        |results| drop(results.remove(0)),
        |results| results[0].list_of_results.clear(),
    ];
    for altered in without {
        let lab = Lab::start(WatchOptions::default()).await;
        lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
        let lease = lab.hub.watch(object(ai(1))).unwrap();
        settle().await;
        let before = lease.snapshot();
        alter(&lab, altered);
        assert!(!lab.client.wildcard_refused(&lab_at()));
        tokio::time::sleep(A_POLL).await;
        assert!(lab.client.wildcard_refused(&lab_at()));
        let snapshot = lease.snapshot();
        assert_eq!((snapshot.state, snapshot.polls), (Phase::Live, 1));
        assert_eq!(snapshot.rows, before.rows);
        drop(lease);
        lab.stop().await;
    }
}

/// A watch of the device's own Device object, its name or its very
/// identifier, beside the question of which device answers: in either
/// order of the results the point has its value and the question its
/// answer.
#[tokio::test(start_paused = true)]
async fn a_watch_of_the_device_object_beside_the_question_of_which_answers() {
    let orders: [Alter; 2] = [
        |results| assert_eq!(results.len(), 2),
        |results| results.reverse(),
    ];
    for watched in [PropertyIdentifier::OBJECT_NAME, ID] {
        for order in orders {
            let lab = Lab::start(WatchOptions::default()).await;
            lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
            let lease = lab.hub.watch(property(device(), watched, None)).unwrap();
            settle().await;
            let before = lease.snapshot();
            alter(&lab, order);
            tokio::time::sleep(A_POLL).await;
            let snapshot = lease.snapshot();
            assert_eq!((snapshot.state, snapshot.polls), (Phase::Live, 1));
            let value = row(&snapshot, watched);
            assert!(value.is_ok(), "{snapshot:?}");
            assert_eq!(value, row(&before, watched));
            assert!(!lab.client.wildcard_refused(&lab_at()), "answered");
            drop(lease);
            lab.stop().await;
        }
    }
}

/// Once a poll has named the watched device, another at its address answers
/// the question with its own instance, and the watched Device object with
/// an unknown-object error: in either order the point is given up as
/// replaced by that device, and has none of its values.
#[tokio::test(start_paused = true)]
async fn another_device_s_answer_is_not_the_watched_device_s() {
    /// The lab device's results as device 9's.
    fn another(results: &mut [ReadAccessResult]) {
        let other = oid(ObjectType::DEVICE, 9);
        results[0].object_identifier = other;
        let own = &mut results[0].list_of_results[0];
        own.property_value = Some(encoded(&PropertyValue::ObjectIdentifier(other)));
        let watched = &mut results[1].list_of_results[0];
        watched.property_value = None;
        watched.error = Some((ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT));
    }
    let orders: [Alter; 2] = [
        |results| another(results),
        |results| {
            another(results);
            results.reverse();
        },
    ];
    for watched in [PropertyIdentifier::OBJECT_NAME, ID] {
        for order in orders {
            let lab = Lab::start(WatchOptions::default()).await;
            lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
            let lease = lab.hub.watch(property(device(), watched, None)).unwrap();
            settle().await;
            tokio::time::sleep(A_POLL).await;
            let before = lease.snapshot();
            assert_eq!((before.state, before.polls), (Phase::Live, 1));
            assert!(row(&before, watched).is_ok(), "{before:?}");
            alter(&lab, order);
            tokio::time::sleep(A_POLL).await;
            let snapshot = lease.snapshot();
            let replaced = Why::Replaced {
                watched: LAB,
                found: 9,
            };
            assert_eq!(snapshot.why, Some(replaced), "{snapshot:?}");
            assert!(snapshot.rows.is_empty(), "{snapshot:?}");
            assert!(!lab.client.wildcard_refused(&lab_at()), "answered");
            drop(lease);
            lab.stop().await;
        }
    }
}
