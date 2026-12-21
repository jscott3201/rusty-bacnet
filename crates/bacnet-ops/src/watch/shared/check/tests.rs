//! How a check read is judged (#3137), on an entry built bare: against the
//! value the first read or a notification reported, never an earlier
//! check's; twice before a silence; by the point's own increment for any
//! number; by the object's COV_Increment only when it is one; and by the
//! decoded value, not its octets.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

use bacnet_encoding::primitives::encode_app_real;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bytes::{Bytes, BytesMut};
use tokio::time::Instant;

use super::super::Shared;
use super::{Verdict, take_increment};
use crate::format::RawRow;
use crate::watch::test_lab::{ai, lab_at, object, oid};
use crate::watch::{Binding, Point, PointOptions, Watched};

const PV: PropertyIdentifier = PropertyIdentifier::PRESENT_VALUE;

fn real(value: f32) -> Bytes {
    let mut buf = BytesMut::new();
    encode_app_real(&mut buf, value);
    buf.freeze()
}

/// An entry of `point`, its first read giving `first` of `property`.
fn first_read(
    point: Point,
    options: PointOptions,
    property: PropertyIdentifier,
    first: Bytes,
) -> Shared {
    let shared = Shared::new((point, options), (1, 0), 4, lab_at());
    let seq = AtomicU64::new(0);
    shared.read(
        &seq,
        vec![(property, Ok(first))],
        false,
        Some(Instant::now()),
    );
    shared
}

/// AI 1's Present_Value, the first read giving 10.0 and the object's
/// COV_Increment `increment`.
fn analog(increment: Option<f64>) -> Shared {
    let shared = first_read(object(ai(1)), PointOptions::default(), PV, real(10.0));
    shared.lock().reference.read_increment(increment);
    shared
}

/// A check read of `property` giving `value`, asked now.
async fn check(shared: &Shared, property: PropertyIdentifier, value: Option<Bytes>) -> Verdict {
    tokio::time::sleep(Duration::from_millis(1)).await;
    let read: Option<Vec<RawRow>> = value.map(|value| vec![(property, Ok(value))]);
    shared.check(&AtomicU64::new(0), read, Instant::now())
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

/// A notification of the point between the two reads clears the suspicion,
/// whichever property it carries, and one of the watched property is the
/// value later reads are judged against.
#[tokio::test(start_paused = true)]
async fn a_notification_between_the_reads_clears_the_suspicion() {
    let shared = analog(Some(1.0));
    assert_eq!(check(&shared, PV, Some(real(12.0))).await, Verdict::Suspect);
    let flags = (
        PropertyIdentifier::STATUS_FLAGS,
        Ok(Bytes::from_static(&[0x82, 0x04, 0x00])),
    );
    shared.lock().reference.notified(PV, &[flags]);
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
    let shared = first_read(point.clone(), own, limit, real(50.0));
    assert_eq!(
        check(&shared, limit, Some(real(50.5))).await,
        Verdict::Agrees
    );
    assert_eq!(
        check(&shared, limit, Some(real(52.0))).await,
        Verdict::Suspect
    );
    // The object's COV_Increment weighs only its Present_Value.
    let shared = first_read(point, PointOptions::default(), limit, real(50.0));
    shared.lock().reference.read_increment(Some(5.0));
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
    let shared = first_read(bv, PointOptions::default(), PV, active);
    let longer = Bytes::from_static(&[0x92, 0x00, 0x01]);
    assert_eq!(check(&shared, PV, Some(longer)).await, Verdict::Agrees);
    let inactive = Bytes::from_static(&[0x91, 0x00]);
    assert_eq!(check(&shared, PV, Some(inactive)).await, Verdict::Suspect);
    // Octets that don't decode are judged as octets: the same agree.
    let torn = Bytes::from_static(&[0x44, 0x41]);
    let shared = first_read(object(ai(1)), PointOptions::default(), PV, torn.clone());
    assert_eq!(check(&shared, PV, Some(torn)).await, Verdict::Agrees);
}
