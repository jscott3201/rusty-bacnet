//! A cap on a device's subscriptions, the points' priorities for them, and
//! a point's own COV increment (#3138). The device never holds more of the
//! hub's subscriptions than the cap, at any moment.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use tokio::time::Instant;

use super::hub::WatchOptions;
use super::stream_tests::ready;
use super::test_lab::{Lab, SUBSCRIBE_COV, SUBSCRIBE_COV_PROPERTY, ai, object, oid, settle};
use super::{Point, PointOptions, State, Watch, WatchError, WatchSettings, Why};

/// BV 1 of the lab device.
pub(super) fn bv1() -> ObjectIdentifier {
    oid(ObjectType::BINARY_VALUE, 1)
}

/// A lab whose hub subscribes at most `max` points of a device.
async fn capped(max: usize) -> Lab {
    let options = WatchOptions {
        max_subscriptions: Some(max),
        ..WatchOptions::default()
    };
    Lab::start(options).await
}

/// The objects the device's table holds subscriptions for.
async fn subscribed(lab: &Lab) -> BTreeSet<ObjectIdentifier> {
    let table = lab.table().await;
    let objects: BTreeSet<_> = table
        .iter()
        .map(|entry| entry.monitored_property_reference.object_identifier)
        .collect();
    assert_eq!(objects.len(), table.len(), "one a point: {table:?}");
    objects
}

/// Each point's latest state, from what the watch has waiting once the lab
/// settled, added to `states`.
async fn states(watch: &mut Watch, states: &mut HashMap<Point, State>) {
    for _ in 0..4 {
        settle().await;
    }
    while let Some(update) = ready(watch) {
        states.insert(update.point, update.state);
    }
}

/// The most of the hub's subscriptions the lab device held at once.
fn most(lab: &Lab) -> usize {
    lab.quirks.held.lock().unwrap().most()
}

fn is_capped(state: Option<&State>) -> bool {
    matches!(state, Some(State::Polled { why: Why::Capped }))
}

fn is_subscribed(state: Option<&State>) -> bool {
    matches!(state, Some(State::Subscribed))
}

/// With a cap of 2 and four points, the first two watched hold the
/// subscriptions and the other two are polled, saying why.
#[tokio::test(start_paused = true)]
async fn a_cap_subscribes_the_first_points_and_polls_the_rest() {
    let lab = capped(2).await;
    let points = [ai(1), ai(2), ai(3), bv1()].map(object);
    let start = Instant::now();
    let mut watch = lab.hub.stream(points.clone()).unwrap();
    let mut seen = HashMap::new();
    states(&mut watch, &mut seen).await;
    assert_eq!(subscribed(&lab).await, BTreeSet::from([ai(1), ai(2)]));
    // A capped point's start asks for no subscription it would give back.
    assert_eq!(lab.sent(SUBSCRIBE_COV, start), 2, "{:?}", lab.services());
    assert_eq!(most(&lab), 2);
    assert!(is_subscribed(seen.get(&points[0])), "{seen:?}");
    assert!(is_subscribed(seen.get(&points[1])), "{seen:?}");
    assert!(is_capped(seen.get(&points[2])), "{seen:?}");
    assert!(is_capped(seen.get(&points[3])), "{seen:?}");
    // Polled: a capped point is read every poll interval.
    let from = Instant::now();
    tokio::time::sleep(Duration::from_secs(25)).await;
    assert!(lab.sent(super::test_lab::RPM, from) >= 2, "polled");
    assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0, "nothing more asked");
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// A higher priority ranks ahead; points of one priority go by which was
/// watched first. A second watch raising a point's priority takes a slot
/// from the lowest-ranked subscribed point, which is cancelled and polled.
#[tokio::test(start_paused = true)]
async fn priority_ranks_ahead_and_ties_go_by_first_watched() {
    let lab = capped(2).await;
    let [one, two, three] = [ai(1), ai(2), ai(3)].map(object);
    let mut watch = lab.hub.stream([]).unwrap();
    let high = PointOptions::default().with_priority(5);
    let added = watch.control().add_with([
        (one.clone(), PointOptions::default()),
        (two.clone(), PointOptions::default()),
        (three.clone(), high),
    ]);
    assert_eq!(added.unwrap(), 3);
    let mut seen = HashMap::new();
    states(&mut watch, &mut seen).await;
    assert_eq!(subscribed(&lab).await, BTreeSet::from([ai(1), ai(3)]));
    assert!(is_capped(seen.get(&two)), "{seen:?}");

    let other = lab.hub.stream([]).unwrap();
    let higher = PointOptions::default().with_priority(9);
    other.control().add_with([(two.clone(), higher)]).unwrap();
    states(&mut watch, &mut seen).await;
    assert_eq!(subscribed(&lab).await, BTreeSet::from([ai(2), ai(3)]));
    assert!(is_capped(seen.get(&one)), "{seen:?}");
    assert!(is_subscribed(seen.get(&two)), "{seen:?}");
    assert_eq!(most(&lab), 2, "the slot's cancel went first");
    drop((watch, other));
    settle().await;
    lab.stop().await;
}

/// Unwatching a subscribed point passes its slot to the next in order.
#[tokio::test(start_paused = true)]
async fn a_slot_let_go_passes_to_the_next_point() {
    let lab = capped(2).await;
    let points = [ai(1), ai(2), ai(3)].map(object);
    let mut watch = lab.hub.stream(points.clone()).unwrap();
    let mut seen = HashMap::new();
    states(&mut watch, &mut seen).await;
    assert_eq!(subscribed(&lab).await, BTreeSet::from([ai(1), ai(2)]));
    assert!(is_capped(seen.get(&points[2])), "{seen:?}");
    assert_eq!(watch.control().remove([&points[0]]).unwrap(), 1);
    states(&mut watch, &mut seen).await;
    assert_eq!(subscribed(&lab).await, BTreeSet::from([ai(2), ai(3)]));
    assert!(is_subscribed(seen.get(&points[2])), "{seen:?}");
    assert_eq!(most(&lab), 2);
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// A point unwatched while its start is subscribing it keeps its slot until
/// the start ends, and its cancel goes before the next point's start takes
/// the slot.
#[tokio::test(start_paused = true)]
async fn a_point_unwatched_while_it_starts_is_cancelled_before_its_slot_passes() {
    let lab = capped(1).await;
    lab.quirks.slow_cov_ack.store(true, Ordering::Relaxed);
    let points = [ai(1), ai(2)].map(object);
    let start = Instant::now();
    let mut watch = lab.hub.stream(points.clone()).unwrap();
    while lab.sent(SUBSCRIBE_COV, start) == 0 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(watch.control().remove([&points[0]]).unwrap(), 1);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut seen = HashMap::new();
    states(&mut watch, &mut seen).await;
    assert_eq!(subscribed(&lab).await, BTreeSet::from([ai(2)]));
    assert!(is_subscribed(seen.get(&points[1])), "{seen:?}");
    assert_eq!(most(&lab), 1, "{:?}", lab.services());
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// A subscription the device took but whose answer was lost keeps the
/// point's slot; ranked out, the point is cancelled before the point that
/// takes the slot subscribes.
#[tokio::test(start_paused = true)]
async fn an_unanswered_subscription_is_cancelled_before_its_slot_passes() {
    let lab = capped(1).await;
    lab.quirks.lose_cov_ack.store(1, Ordering::Relaxed);
    let [one, two] = [ai(1), ai(2)].map(object);
    let mut watch = lab.hub.stream([one.clone(), two.clone()]).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut seen = HashMap::new();
    states(&mut watch, &mut seen).await;
    // The other starts only after the next poll (#3188), which shows this
    // one live again.
    assert!(!seen.contains_key(&two), "{seen:?}");
    let unanswered = matches!(
        seen.get(&one),
        Some(State::Unreachable {
            why: Why::NoAnswer(_)
        })
    );
    assert!(unanswered, "{seen:?}");
    assert_eq!(subscribed(&lab).await, BTreeSet::from([ai(1)]), "taken");
    tokio::time::sleep(Duration::from_secs(9)).await;
    states(&mut watch, &mut seen).await;
    assert!(is_capped(seen.get(&two)), "{seen:?}");

    let other = lab.hub.stream([]).unwrap();
    let ahead = PointOptions::default().with_priority(5);
    other.control().add_with([(two.clone(), ahead)]).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    states(&mut watch, &mut seen).await;
    assert_eq!(subscribed(&lab).await, BTreeSet::from([ai(2)]));
    assert!(is_capped(seen.get(&one)), "{seen:?}");
    assert!(is_subscribed(seen.get(&two)), "{seen:?}");
    assert_eq!(most(&lab), 1, "{:?}", lab.services());
    drop((watch, other));
    settle().await;
    lab.stop().await;
}

/// A point's own increment subscribes its Present_Value by
/// SubscribeCOVProperty with that increment, and its cancel goes the same
/// way. Nothing is written to the object.
#[tokio::test(start_paused = true)]
async fn a_points_own_increment_subscribes_the_property_with_it() {
    let lab = Lab::start(WatchOptions::default()).await;
    let point = object(ai(1));
    let mut watch = lab.hub.stream([]).unwrap();
    let options = PointOptions::default().with_cov_increment(0.5);
    let from = Instant::now();
    watch
        .control()
        .add_with([(point.clone(), options)])
        .unwrap();
    let mut seen = HashMap::new();
    states(&mut watch, &mut seen).await;
    assert!(is_subscribed(seen.get(&point)), "{seen:?}");
    assert_eq!(lab.sent(SUBSCRIBE_COV_PROPERTY, from), 1);
    assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0);
    let table = lab.table().await;
    assert_eq!(table.len(), 1, "{table:?}");
    let reference = &table[0].monitored_property_reference;
    assert_eq!(reference.object_identifier, ai(1));
    assert_eq!(
        reference.property_identifier,
        PropertyIdentifier::PRESENT_VALUE.to_raw()
    );
    assert_eq!(table[0].cov_increment, Some(0.5));
    assert_eq!(watch.control().remove([&point]).unwrap(), 1);
    states(&mut watch, &mut seen).await;
    assert!(lab.table().await.is_empty(), "cancelled by property");
    assert!(!lab.services().contains(&15), "no WriteProperty");
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// A device that won't take SubscribeCOVProperty polls a point with an
/// increment of its own, saying why, and asks again for no point with one;
/// a point without one still subscribes by SubscribeCOV.
#[tokio::test(start_paused = true)]
async fn a_refused_increment_polls_the_point_with_its_reason() {
    let lab = Lab::start(WatchOptions::default()).await;
    lab.quirks
        .refuse_cov_property
        .store(true, Ordering::Relaxed);
    let [one, two, three] = [ai(1), ai(2), ai(3)].map(object);
    let mut watch = lab.hub.stream([]).unwrap();
    let options = PointOptions::default().with_cov_increment(0.5);
    let from = Instant::now();
    watch
        .control()
        .add_with([
            (one.clone(), options),
            (two.clone(), PointOptions::default()),
            (three.clone(), options),
        ])
        .unwrap();
    let mut seen = HashMap::new();
    states(&mut watch, &mut seen).await;
    assert!(
        matches!(
            seen.get(&one),
            Some(State::Polled {
                why: Why::IncrementRefused(_)
            })
        ),
        "{seen:?}"
    );
    assert!(
        matches!(
            seen.get(&three),
            Some(State::Polled {
                why: Why::IncrementRefused(_)
            })
        ),
        "{seen:?}"
    );
    assert!(is_subscribed(seen.get(&two)), "{seen:?}");
    assert_eq!(lab.sent(SUBSCRIBE_COV_PROPERTY, from), 1, "asked once");
    assert_eq!(subscribed(&lab).await, BTreeSet::from([ai(2)]));
    assert!(!lab.services().contains(&15), "no WriteProperty");
    drop(watch);
    settle().await;
    lab.stop().await;
}

/// An increment that isn't a finite value of zero or more is refused, as
/// is one a point watched already doesn't carry; joining with none is
/// fine. A cap of no subscriptions is refused.
#[tokio::test(start_paused = true)]
async fn increments_and_caps_are_checked() {
    let lab = Lab::start(WatchOptions::default()).await;
    let point = object(ai(1));
    let watch = lab.hub.stream([]).unwrap();
    for bad in [f32::NAN, f32::INFINITY, -0.5] {
        let options = PointOptions::default().with_cov_increment(bad);
        let refused = watch.control().add_with([(point.clone(), options)]);
        assert!(matches!(refused, Err(WatchError::Settings(_))), "{bad}");
    }
    let half = PointOptions::default().with_cov_increment(0.5);
    watch.control().add_with([(point.clone(), half)]).unwrap();
    let other = lab.hub.stream([]).unwrap();
    let one = PointOptions::default().with_cov_increment(1.0);
    let refused = other.control().add_with([(point.clone(), one)]);
    assert!(
        matches!(refused, Err(WatchError::Settings(_))),
        "{refused:?}"
    );
    assert_eq!(
        other.control().add_with([(point.clone(), half)]).unwrap(),
        1
    );
    let third = lab.hub.stream([point.clone()]).unwrap();
    assert_eq!(lab.hub.stats().points, 1, "one entry, three watches");

    assert!(
        WatchSettings::default()
            .with_max_subscriptions(0)
            .validate()
            .is_err()
    );
    assert!(
        WatchSettings::default()
            .with_max_subscriptions(1)
            .validate()
            .is_ok()
    );
    drop((watch, other, third));
    settle().await;
    lab.stop().await;
}
