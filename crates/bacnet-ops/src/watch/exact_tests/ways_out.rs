//! Every way a value reaches a point, met by another device; and the rules of
//! other points that end where a point names its device's instance.

use bacnet_types::enums::ObjectType;

use super::super::hub::Reads;
use super::super::test_lab::oid;
use super::bench::{Cov, Rpm, World, point_of};
use super::*;

/// The devices a watch goes another way on, by what makes it.
fn devices() -> Vec<(&'static str, Unit)> {
    let of = |change: fn(&mut Unit)| Unit::new(N).with(change);
    vec![
        ("one that takes all", of(|_| {})),
        ("too large", of(|unit| unit.most = 7)),
        ("too large and unanswered", {
            of(|unit| (unit.most, unit.drops) = (7, true))
        }),
        ("no RPM", of(|unit| unit.rpm = Rpm::Refuses)),
        ("RPM unanswered", {
            of(|unit| (unit.most, unit.drops) = (0, true))
        }),
        ("a silent object", of(|unit| unit.silent = [2].into())),
        ("no subscriptions", of(|unit| unit.cov = Cov::Refuses)),
        ("no notifications", of(|unit| unit.notifies = false)),
    ]
}

/// Whichever request of the first minutes is the first that another device
/// gets, no value, name, unit or text of it is taken: not of a first read, a
/// group, a poll, one of its splits, a row or a point asked alone, a check
/// read, a request that tells the size or the service, nor a notification.
/// All points are given up once it was asked for the proof, nothing else goes
/// from there, and they are live again soon after the right one is back.
async fn whichever_request_another_device_gets(devices: Vec<(&'static str, Unit)>) {
    let value = |subscribe| WatchOptions {
        subscribe,
        reads: Reads::value(),
        check_every: Some(Duration::from_secs(30)),
        ..options()
    };
    let mut met = 0;
    for (kind, device) in devices {
        for options in [value(false), value(true)] {
            for nth in 0.. {
                let units = vec![device.clone(), Unit::new(OTHER)];
                let bench = Bench::start(units, Some(N), options.clone()).await;
                let mut count = 0;
                bench.meets(move |world: &mut World, _| {
                    if count == nth {
                        world.put(Some(OTHER));
                    }
                    count += 1;
                    true
                });
                let from = Instant::now();
                let mut seen = Seen::of(&bench, 4);
                let binary = point_of(Some(N), oid(ObjectType::BINARY_VALUE, 1));
                let binary = bench.hub.watch(binary).unwrap();
                seen.samples.push(binary.samples());
                seen.leases.push(binary);
                seen.after(100).await;
                let what = format!("{kind}, {}, {nth}", options.subscribe);
                let sent = bench.sent(from);
                let Some(first) = sent.iter().position(|went| went.to == Some(OTHER)) else {
                    // No request is left.
                    assert!(nth > 5, "{what}");
                    drop(seen);
                    bench.stop().await;
                    break;
                };
                met += 1;
                assert!(seen.is_clean(), "{what}: {:?}", seen.marks);
                let proof = sent.iter().position(|went| went.proof == Some(false));
                let last = sent.last().map(|went| went.at).unwrap();
                match proof {
                    Some(proof) => {
                        let after = &sent[proof + 1..];
                        let probes = |went: &&super::bench::Went| went.asks.proves();
                        let other = after.iter().filter(|went| !probes(went));
                        let other: Vec<&Asks> = other.map(|went| &went.asks).collect();
                        assert_eq!(other, [&Asks::Wildcard], "{what}: {after:?}");
                        let told = seen.told();
                        assert!(seen.all_replaced(Some(OTHER)), "{what}: {told:?}");
                    }
                    // It came with one of the last, and not with a proof.
                    None => assert!(sent.len() - first < 12, "{what}: {last:?}, {sent:?}"),
                }
                bench.meets(|world: &mut World, _| {
                    world.put(Some(N));
                    true
                });
                seen.after(75).await;
                let live =
                    |lease: &Lease| is_live(lease) || lease.snapshot().why == Some(Why::Unanswered);
                assert!(seen.leases.iter().all(live), "{what}: {:?}", seen.told());
                drop(seen);
                bench.stop().await;
            }
        }
    }
    assert!(met > 100, "{met}");
}

#[tokio::test(start_paused = true)]
async fn nothing_is_taken_whichever_request_another_device_gets() {
    let mut devices = devices();
    devices.truncate(4);
    whichever_request_another_device_gets(devices).await;
}

#[tokio::test(start_paused = true)]
async fn nothing_is_taken_whichever_request_another_device_gets_2() {
    let devices = devices().split_off(4);
    whichever_request_another_device_gets(devices).await;
}
