//! How a point that names its device's instance is made, and that it is
//! another point than one of the address alone.

use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;

use super::bench::{here, point, point_of};
use super::*;
use crate::watch::hub::HubStats;
use crate::watch::test_lab::oid;
use crate::watch::{Binding, PointOptions, WatchError, Watched};

/// A point of an address, as a pinned handle makes it, may name the instance
/// too; one that follows an instance has no address to name it at.
#[test]
fn a_point_of_an_address_may_name_the_instance() {
    let input = oid(ObjectType::ANALOG_INPUT, 1);
    let made = point_of(None, input).exactly(N).unwrap();
    assert_eq!(made, point(1));
    assert_eq!(made.to_string(), format!("{N}@{} analog-input:1", here()));
    assert_eq!(made.device.address(), Some(&here()));
    assert_eq!(made.device.instance(), Some(N));
    // One that names an instance already names the other one then.
    assert_eq!(made.exactly(OTHER).unwrap().device.instance(), Some(OTHER));

    let mut follows = point(1);
    follows.device = Binding::Follows {
        instance: N,
        network: None,
    };
    let refused = follows.exactly(N).unwrap_err();
    assert!(matches!(refused, WatchError::Settings(_)), "{refused:?}");
}

/// Every device answers for instance 4194303, so it names none: a point with
/// it is refused as it is made, and as it is watched, with nothing sent.
#[tokio::test(start_paused = true)]
async fn the_instance_every_device_answers_for_is_refused() {
    let bench = Bench::start(both(), None, options()).await;
    let from = Instant::now();
    let input = oid(ObjectType::ANALOG_INPUT, 1);
    let made = |instance| point_of(None, input).exactly(instance);
    for taken in [0, ObjectIdentifier::MAX_ADDRESSABLE_INSTANCE] {
        assert_eq!(made(taken).unwrap().device.instance(), Some(taken));
    }
    for refused in [
        ObjectIdentifier::WILDCARD_INSTANCE,
        ObjectIdentifier::WILDCARD_INSTANCE + 1,
        u32::MAX,
    ] {
        let error = made(refused).unwrap_err();
        assert!(matches!(error, WatchError::Settings(_)), "{error:?}");
        assert!(error.to_string().contains("0 to 4194302"), "{error}");
        // The point's fields are public: the hub looks too, before it takes
        // any of the points.
        let points = vec![
            (point(2), PointOptions::default()),
            (point_of(Some(refused), input), PointOptions::default()),
        ];
        assert_eq!(bench.hub.watch_all(points).unwrap_err(), error);
    }
    after(60).await;
    let HubStats { points, .. } = bench.hub.stats();
    assert_eq!((points, bench.sent(from).len()), (0, 0));
    bench.stop().await;
}

/// A watch of the address alone, beside one that names the instance, is
/// another point: it takes the other device's values where that is there as it
/// starts, and each has requests of its own.
#[tokio::test(start_paused = true)]
async fn a_point_of_the_address_alone_is_another_point() {
    let bench = Bench::start(both(), None, polls()).await;
    let input = oid(ObjectType::ANALOG_INPUT, 1);
    let mut named = Seen::of(&bench, 1);
    let bare = vec![(point_of(None, input), PointOptions::default())];
    let bare = bench.hub.watch_all(bare).unwrap();
    named.after(30).await;
    assert!(named.all_live() && is_live(&bare[0]));
    assert_eq!(bench.hub.stats().points, 2);
    // At least two requests a poll, one of them with the proof.
    let from = Instant::now();
    named.after(60).await;
    let polls = bench.count(from, |asks| matches!(asks, Asks::Batch(Some(N), _)));
    // The other asks in its own polls which device answers.
    let any = ObjectIdentifier::WILDCARD_INSTANCE;
    let bare_polls = bench.count(
        from,
        |asks| matches!(asks, Asks::Batch(at_most, _) if at_most.is_none_or(|asked| asked == any)),
    );
    assert_eq!((polls, bare_polls), (6, 6), "{:?}", bench.asked(from));

    bench.world(|world| world.put(Some(OTHER)));
    drop(bare);
    named.after(30).await;
    let bare = vec![(point_of(None, input), PointOptions::default())];
    let bare = bench.hub.watch_all(bare).unwrap();
    named.after(30).await;
    assert!(named.is_clean() && named.all_replaced(Some(OTHER)));
    let said = bare[0].snapshot();
    assert_eq!(
        (said.state, marks(&said.rows)),
        (Phase::Live, BTreeSet::from([2]))
    );
    drop((named, bare));
    bench.stop().await;
}

/// A point may watch what the proof itself reads: the one answer gives both.
#[tokio::test(start_paused = true)]
async fn a_point_may_watch_what_the_proof_reads() {
    for rpm in [super::bench::Rpm::Takes, super::bench::Rpm::Refuses] {
        let units = both()
            .into_iter()
            .map(|unit| unit.with(|unit| unit.rpm = rpm));
        let bench = Bench::start(units.collect(), None, polls()).await;
        let mut own = point_of(Some(N), oid(ObjectType::DEVICE, N));
        own.watched = Watched::Property {
            property: PropertyIdentifier::OBJECT_IDENTIFIER,
            index: None,
        };
        let points = vec![(own, PointOptions::default())];
        let mut seen = Seen::new(bench.hub.watch_all(points).unwrap());
        seen.after(30).await;
        assert_eq!(seen.told()[0].0, Phase::Live);
        let value = seen.snapshots()[0].rows[0].1.clone().unwrap();
        // Application tag 12, and the object's type and instance.
        assert_eq!(value[..], [0xC4, 0x02, 0x00, 0x02, 0xBC]);
        bench.world(|world| world.put(Some(OTHER)));
        seen.after(30).await;
        assert!(seen.all_replaced(Some(OTHER)), "{:?}", seen.told());
        drop(seen);
        bench.stop().await;
    }
}
