//! How a check read is judged (#3137), on an entry built bare: against the
//! value the first read or a notification reported, never an earlier
//! check's, and nothing once a start goes out; twice before a silence, any
//! notification in between clearing it; by the point's own increment for
//! any number; by the object's COV_Increment only when it is one; by the
//! decoded value, not its octets; and a NaN as a value of its own.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

use bacnet_encoding::primitives::encode_app_real;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bytes::{Bytes, BytesMut};
use tokio::time::Instant;

use super::super::Shared;
use super::{Checks, Verdict, take_increment};
use crate::client::batch::when;
use crate::format::RawRow;
use crate::watch::test_lab::{ai, lab_at, object, oid};
use crate::watch::{Binding, Point, PointOptions, Watched};

const PV: PropertyIdentifier = PropertyIdentifier::PRESENT_VALUE;

fn real(value: f32) -> Bytes {
    let mut buf = BytesMut::new();
    encode_app_real(&mut buf, value);
    buf.freeze()
}

/// An entry of `point`, its start's first read giving `first` of
/// `property` and the object's COV_Increment `increment`.
fn first_read(
    (point, options): (Point, PointOptions),
    property: PropertyIdentifier,
    first: Bytes,
    increment: Option<f64>,
) -> Shared {
    let shared = Shared::new((point, options), (1, 0), 4, lab_at());
    shared.lock().reference.restart();
    shared.lock().reference.measured(increment);
    let seq = AtomicU64::new(0);
    shared.read(
        &seq,
        vec![(property, Ok(first))],
        false,
        Some(Instant::now()),
        when(),
    );
    shared
}

/// AI 1's Present_Value, the first read giving 10.0 and the object's
/// COV_Increment `increment`.
fn analog(increment: Option<f64>) -> Shared {
    first_read(ai1(), PV, real(10.0), increment)
}

fn ai1() -> (Point, PointOptions) {
    (object(ai(1)), PointOptions::default())
}

/// A notification of the point carrying its Status_Flags alone.
fn flags() -> RawRow {
    let flags = Bytes::from_static(&[0x82, 0x04, 0x00]);
    (PropertyIdentifier::STATUS_FLAGS, Ok(flags))
}

/// A check read of `property` giving `value`, asked now.
async fn check(shared: &Shared, property: PropertyIdentifier, value: Option<Bytes>) -> Verdict {
    let read = value.map(|value| vec![(property, Ok(value))]);
    checked(shared, Checks::Due, read).await
}

/// A read of AI 1's Present_Value for a call, giving `value`, asked now.
async fn called(shared: &Shared, value: Option<f32>) -> Verdict {
    let read = value.map(|value| vec![(PV, Ok(real(value)))]);
    checked(shared, Checks::Called, read).await
}

async fn checked(shared: &Shared, checks: Checks, read: Option<Vec<RawRow>>) -> Verdict {
    tokio::time::sleep(Duration::from_millis(1)).await;
    let asked = (checks, Instant::now());
    shared.check(&AtomicU64::new(0), read, asked, when())
}

/// Checks of values that wander within the increment of the value the
/// first read reported are never against the subscription, however far
/// one is from the last: an earlier check read is no reference.
#[tokio::test(start_paused = true)]
async fn values_wandering_within_the_increment_agree() {
    let shared = analog(Some(1.0));
    for value in [10.9, 9.85, 10.95, 9.05] {
        assert_eq!(
            check(&shared, PV, Some(real(value))).await,
            Verdict::Agrees,
            "{value}"
        );
    }
    let snapshot = shared.snapshot();
    assert_eq!((snapshot.checks, snapshot.silences), (4, 0));
    assert_eq!(snapshot.rows[0].1, Ok(real(9.05)), "each read is delivered");
}

/// One read past the increment makes the point suspect; a second one finds
/// the subscription silent, counted once.
#[tokio::test(start_paused = true)]
async fn two_disagreeing_reads_are_a_silence() {
    let shared = analog(Some(1.0));
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Suspect);
    assert!(shared.suspect());
    assert_eq!(shared.snapshot().silences, 0);
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Silent);
    assert!(!shared.suspect());
    assert_eq!(shared.snapshot().silences, 1);
}

/// Reads for calls never find a silence, however many disagree: the point
/// stays suspect, also after one with no value, for the check that is due.
/// One that agrees clears it.
#[tokio::test(start_paused = true)]
async fn a_read_for_a_call_finds_no_silence() {
    let shared = analog(Some(1.0));
    assert_eq!(called(&shared, Some(12.0)).await, Verdict::Suspect);
    for value in [Some(12.0), None, Some(13.0)] {
        assert_eq!(called(&shared, value).await, Verdict::Still, "{value:?}");
        assert!(shared.suspect());
    }
    assert_eq!(shared.snapshot().check_failures, 1);
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Silent);
    assert_eq!(called(&shared, Some(12.0)).await, Verdict::Suspect);
    assert_eq!(called(&shared, Some(10.5)).await, Verdict::Agrees);
    assert!(!shared.suspect());
}

/// Without the increment that weighs the value a read for a call says
/// nothing: it starts no suspicion, and clears none that a check started, with
/// whichever value or none; and later checks aren't compared with it.
#[tokio::test(start_paused = true)]
async fn a_read_for_a_call_says_nothing_while_the_increment_is_unknown() {
    let shared = analog(None);
    for value in [Some(50.0), None] {
        assert_eq!(called(&shared, value).await, Verdict::Unjudged);
        assert!(!shared.suspect(), "{value:?}");
    }
    let first = check(&shared, PV, Some(real(50.0))).await;
    assert_eq!(first, Verdict::Suspect, "against the 10.0 reported");
    for value in [Some(10.0), None, Some(50.0)] {
        assert_eq!(called(&shared, value).await, Verdict::Unjudged);
        assert!(shared.suspect(), "{value:?}");
    }
    assert_eq!(check(&shared, PV, Some(real(50.0))).await, Verdict::Silent);
    let snapshot = shared.snapshot();
    assert_eq!(snapshot.checks, 5, "each value is delivered");
    assert_eq!(snapshot.check_failures, 2, "and each failure counted");
    // The value notified while the read is out is newer.
    let later = Instant::now() + Duration::from_secs(1);
    shared.lock().notified.insert(PV, later);
    assert_eq!(called(&shared, Some(50.0)).await, Verdict::Unjudged);
}

/// Its own increment weighs a point's value too, and the object's once a read
/// has it.
#[tokio::test(start_paused = true)]
async fn a_read_for_a_call_is_judged_by_a_known_increment() {
    let shared = analog(None);
    shared.lock().reference.measures(Some(1.0));
    shared.lock().reference.measures(None);
    assert_eq!(called(&shared, Some(10.5)).await, Verdict::Agrees);
    assert_eq!(called(&shared, Some(50.0)).await, Verdict::Suspect);
    let own = PointOptions::default().with_cov_increment(2.0);
    let shared = first_read((object(ai(1)), own), PV, real(10.0), None);
    assert_eq!(called(&shared, Some(50.0)).await, Verdict::Suspect);
}

/// A notification of the point between the two reads clears the suspicion,
/// whichever property it carries, and one of the watched property is the
/// value later reads are judged against.
#[tokio::test(start_paused = true)]
async fn a_notification_between_the_reads_clears_the_suspicion() {
    let shared = analog(Some(1.0));
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Suspect);
    shared.lock().reference.notified(PV, &[flags()]);
    assert_eq!(
        check(&shared, PV, Some(real(12.0))).await,
        Verdict::Suspect,
        "suspect again, not silent"
    );
    shared
        .lock()
        .reference
        .notified(PV, &[(PV, Ok(real(12.0)))]);
    assert_eq!(check(&shared, PV, Some(real(12.5))).await, Verdict::Agrees);
}

/// A start's first read, of a new subscription, ends a suspicion of the old
/// one.
#[tokio::test(start_paused = true)]
async fn a_first_read_clears_the_suspicion() {
    let shared = analog(Some(1.0));
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Suspect);
    let seq = AtomicU64::new(0);
    shared.read(
        &seq,
        vec![(PV, Ok(real(10.0)))],
        false,
        Some(Instant::now()),
        when(),
    );
    assert!(!shared.suspect());
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Suspect);
}

/// A confirming read back within the increment, or one that gets no value,
/// clears the suspicion.
#[tokio::test(start_paused = true)]
async fn a_confirming_read_that_agrees_or_fails_clears_it() {
    let shared = analog(Some(1.0));
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Suspect);
    assert_eq!(check(&shared, PV, Some(real(10.5))).await, Verdict::Agrees);
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Suspect);
    assert_eq!(check(&shared, PV, None).await, Verdict::Agrees);
    assert_eq!(shared.snapshot().check_failures, 1);
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Suspect);
}

/// A point's own increment weighs any watched value that is a number: here
/// a property watch of a limit, which no object clause reports by an
/// increment.
#[tokio::test(start_paused = true)]
async fn a_points_own_increment_weighs_any_number() {
    let limit = PropertyIdentifier::HIGH_LIMIT;
    let point = Point {
        device: Binding::At(lab_at()),
        object: ai(1),
        watched: Watched::Property {
            property: limit,
            index: None,
        },
    };
    let own = PointOptions::default().with_cov_increment(1.0);
    let shared = first_read((point.clone(), own), limit, real(50.0), None);
    assert_eq!(
        check(&shared, limit, Some(real(50.5))).await,
        Verdict::Agrees
    );
    assert_eq!(
        check(&shared, limit, Some(real(52.0))).await,
        Verdict::Suspect
    );
    // The object's COV_Increment weighs only its Present_Value.
    let shared = first_read(
        (point, PointOptions::default()),
        limit,
        real(50.0),
        Some(5.0),
    );
    assert_eq!(
        check(&shared, limit, Some(real(52.0))).await,
        Verdict::Suspect
    );
}

/// The object's COV_Increment counts only as a finite value of zero or
/// more, its row taken out when it was read for the checks alone; without
/// one any change disagrees, and equal values never do, whatever the
/// increment.
#[tokio::test(start_paused = true)]
async fn only_a_sound_device_increment_is_taken() {
    let increment = PropertyIdentifier::COV_INCREMENT;
    for (value, taken) in [
        (-1.0, None),
        (f32::NAN, None),
        (f32::INFINITY, None),
        (0.5, Some(0.5)),
    ] {
        let mut rows: Vec<RawRow> = vec![(PV, Ok(real(10.0))), (increment, Ok(real(value)))];
        assert_eq!(take_increment(&mut rows, false), taken, "{value}");
        assert_eq!(rows.len(), 2, "shown: the reads asked for it");
        assert_eq!(take_increment(&mut rows, true), taken, "{value}");
        assert_eq!(rows.len(), 1, "read for the checks alone");
    }
    let shared = analog(None);
    assert_eq!(check(&shared, PV, Some(real(10.0))).await, Verdict::Agrees);
    assert_eq!(check(&shared, PV, Some(real(10.1))).await, Verdict::Suspect);
    let shared = analog(Some(-1.0));
    assert_eq!(
        check(&shared, PV, Some(real(10.0))).await,
        Verdict::Agrees,
        "equal"
    );
}

/// A binary value the device encodes in more octets than needed is the
/// same value: not a disagreement. Another value is one.
#[tokio::test(start_paused = true)]
async fn the_same_value_encoded_another_way_agrees() {
    let bv = object(oid(ObjectType::BINARY_VALUE, 1));
    let active = Bytes::from_static(&[0x91, 0x01]);
    let shared = first_read((bv, PointOptions::default()), PV, active, None);
    let longer = Bytes::from_static(&[0x92, 0x00, 0x01]);
    assert_eq!(check(&shared, PV, Some(longer)).await, Verdict::Agrees);
    let inactive = Bytes::from_static(&[0x91, 0x00]);
    assert_eq!(check(&shared, PV, Some(inactive)).await, Verdict::Suspect);
    // Octets that don't decode are judged as octets: the same agree.
    let torn = Bytes::from_static(&[0x44, 0x41]);
    let shared = first_read(ai1(), PV, torn.clone(), None);
    assert_eq!(check(&shared, PV, Some(torn)).await, Verdict::Agrees);
}

/// A notification of the point processed while a read is out, whichever
/// property it carries, keeps that read from disagreeing: the first read
/// marks nothing, and a confirming read finds no silence.
#[tokio::test(start_paused = true)]
async fn a_notification_of_any_property_while_a_read_is_out_counts() {
    let seq = AtomicU64::new(0);
    let far = || Some(vec![(PV, Ok(real(12.0)))]);
    let shared = analog(Some(1.0));
    let asked = Instant::now();
    tokio::time::sleep(Duration::from_millis(1)).await;
    shared.lock().reference.notified(PV, &[flags()]);
    assert_eq!(
        shared.check(&seq, far(), (Checks::Due, asked), when()),
        Verdict::Agrees
    );
    assert!(!shared.suspect());

    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Suspect);
    let asked = Instant::now();
    tokio::time::sleep(Duration::from_millis(1)).await;
    shared.lock().reference.notified(PV, &[flags()]);
    assert_eq!(
        shared.check(&seq, far(), (Checks::Due, asked), when()),
        Verdict::Agrees
    );
    assert!(!shared.suspect());
    assert_eq!(shared.snapshot().silences, 0);
}

/// A start leaves nothing to disagree with: a suspicion ends, and a read
/// far from the old value agrees until a notification reports one. A
/// notification after a start's first shows the device notifies changes,
/// and that is kept across starts; a start's first shows nothing.
#[tokio::test(start_paused = true)]
async fn a_start_leaves_nothing_to_disagree_with() {
    let shared = analog(Some(1.0));
    let before = Instant::now();
    tokio::time::sleep(Duration::from_millis(1)).await;
    shared.lock().reference.notified(PV, &[flags()]);
    assert!(!shared.renotified_since(before), "the start's first");
    shared.lock().reference.notified(PV, &[flags()]);
    assert!(shared.renotified_since(before), "a later one");
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Suspect);
    shared.lock().reference.restart();
    assert!(!shared.suspect());
    assert!(shared.renotified_since(before), "kept across starts");
    let restarted = Instant::now();
    tokio::time::sleep(Duration::from_millis(1)).await;
    shared.lock().reference.notified(PV, &[flags()]);
    assert!(
        !shared.renotified_since(restarted),
        "the next start's first"
    );
    // The start ends, its first read having no COV_Increment.
    shared.lock().reference.measured(None);
    assert_eq!(check(&shared, PV, Some(real(50.0))).await, Verdict::Agrees);
    assert_eq!(check(&shared, PV, Some(real(50.0))).await, Verdict::Agrees);
    shared
        .lock()
        .reference
        .notified(PV, &[(PV, Ok(real(50.0)))]);
    assert_eq!(check(&shared, PV, Some(real(50.5))).await, Verdict::Suspect);
}

/// A NaN agrees with another NaN, encoded alike or not, and disagrees with
/// any number, with an increment or without.
#[tokio::test(start_paused = true)]
async fn a_nan_agrees_only_with_a_nan() {
    let other_nan = f32::from_bits(0x7FC0_0001);
    assert!(other_nan.is_nan() && real(other_nan) != real(f32::NAN));
    for increment in [Some(1.0), None] {
        let nan = first_read(ai1(), PV, real(f32::NAN), increment);
        for same in [f32::NAN, other_nan] {
            let verdict = check(&nan, PV, Some(real(same))).await;
            assert_eq!(verdict, Verdict::Agrees, "{increment:?}");
        }
        let back = check(&nan, PV, Some(real(10.0))).await;
        assert_eq!(back, Verdict::Suspect, "back from NaN, {increment:?}");
        let number = first_read(ai1(), PV, real(10.0), increment);
        let gone = check(&number, PV, Some(real(f32::NAN))).await;
        assert_eq!(gone, Verdict::Suspect, "gone to NaN, {increment:?}");
    }
}
