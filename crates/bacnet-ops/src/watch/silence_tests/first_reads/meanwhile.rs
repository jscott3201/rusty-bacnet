//! What goes on while the points of a lost request are asked for one by one:
//! the application's own requests, and the device going elsewhere.

use std::sync::{Arc, Mutex};

use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::traits::BACnetObject;
use bacnet_types::enums::EngineeringUnits;

use super::support::*;
use super::*;
use crate::client::batch::{self, BatchRow, Cut};
use crate::device::test_bus::{self, Bus, N, at};
use crate::watch::hub::Hub;

/// The application reads the device again and again, without a pause, each
/// time by a request of its own: one of them goes between any two asks of
/// the search, none waits for more than one ask, and the search takes the
/// asks it takes without them.
#[tokio::test(start_paused = true)]
async fn the_applications_requests_go_between_the_asks() {
    const SILENT: [u32; 4] = [2, 5, 9, 12];
    for requests in REQUESTS {
        let mut lost = Vec::new();
        for reads in [false, true] {
            let what = format!("{requests:?}, the application reads: {reads}");
            let set = |case: &Case| {
                let silent = SILENT.iter().map(|input| ai(*input)).collect();
                case.lab.silent(|quirk| quirk.objects = silent);
            };
            let (count, options) = ((16, 17), two(SELDOM));
            let watched = Watched::among(count, options, (requests, 0), set).await;
            let took = Arc::<Mutex<Vec<(Instant, Duration)>>>::default();
            let app = reads.then(|| {
                let (client, took) = (watched.case.lab.client.clone(), Arc::clone(&took));
                let at = watched.case.lab.at.clone();
                tokio::spawn(async move {
                    let property = PropertyIdentifier::PRESENT_VALUE;
                    let rows = [BatchRow {
                        key: 17,
                        object: ai(17),
                        wanted: vec![(property, None)],
                        one_by_one: 1,
                        origin: None,
                        cut: Cut::No,
                    }];
                    loop {
                        let from = Instant::now();
                        let (low, limits) = (client.low_level(), client.limits());
                        let read = batch::read(low, limits, &at, &rows, true).await;
                        read.expect("it answers");
                        took.lock().unwrap().push((from, from.elapsed()));
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
            });
            let known = || SILENT.iter().all(|input| unanswered(watched.point(*input)));
            wait(HOUR, &what, known).await;
            let others = (1..=16).filter(|input| !SILENT.contains(input));
            assert!(watched.live(others), "{what}");
            assert_eq!(limit(&watched), None, "{what}");
            let mut asks = watched.asks(watched.from);
            asks.retain(|ask| ask.lost);
            if let Some(app) = app {
                app.abort();
                let took = took.lock().unwrap().clone();
                let longest = took.iter().map(|(_, took)| *took).max().unwrap();
                let one = watched.case.first().max(watched.case.one);
                assert!(longest <= one + TICK, "{what}: {longest:?}");
                // The repeats of one are no ask of their own.
                let ends = took.iter().map(|(from, took)| *from + *took);
                let ends: Vec<Instant> = ends.collect();
                for two in asks.windows(2).filter(|two| two[0].inputs != two[1].inputs) {
                    let between = ends.iter().any(|end| (two[0].at..=two[1].at).contains(end));
                    assert!(between, "{what}: none between {two:?}");
                }
            }
            lost.push(shown(&asks));
            watched.stop().await;
        }
        assert_eq!(lost[0], lost[1], "{requests:?}");
    }
}

/// The device goes to another address while the points of a lost request are
/// asked for, after so many of the requests that follow it. The points that
/// follow it all have their values from there, none is given up, and nothing
/// is learnt of the new address.
#[tokio::test(start_paused = true)]
async fn a_device_that_moves_during_the_search_is_followed() {
    let inputs = |station: &str| {
        let input = |n| -> Box<dyn BACnetObject> {
            let name = format!("{station} {n}");
            Box::new(AnalogInputObject::new(n, name, EngineeringUnits::DEGREES_CELSIUS).unwrap())
        };
        (1..=16).map(input).collect::<Vec<_>>()
    };
    for goes_after in 0..=18 {
        let what = format!("gone after {goes_after} requests");
        let bus = Bus::new();
        let mut servers = vec![test_bus::server_with(bus.port(2), N, inputs("old")).await];
        let (client, _) = test_bus::client(&bus).await;
        bus.i_am(2, N);
        settle().await;
        client.device(N).await.unwrap();
        test_bus::past_provisional().await;
        let options = WatchOptions {
            reads: alone(true),
            ..polling()
        };
        let hub = Hub::new(client.clone(), options).unwrap();
        bus.lose(2, 1);
        let points = (1..=16).map(|input| {
            let point = Point {
                device: Binding::Follows {
                    instance: N,
                    network: None,
                },
                ..object_at(&at(2), ai(input))
            };
            (point, PointOptions::default())
        });
        let leases = hub.watch_all(points.collect()).unwrap();
        settle().await;
        // The group went, and is lost.
        bus.lose_after(2, goes_after, usize::MAX);
        servers.push(test_bus::server_with(bus.port(3), N, inputs("new")).await);
        // Nor does it hear who asks for it, once it is lost.
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        bus.silence(2);
        let there = |lease: &Lease| {
            let snapshot = lease.snapshot();
            assert!(
                !matches!(snapshot.state, Phase::Gone),
                "{what}: {snapshot:?}"
            );
            snapshot.moved.is_some_and(|moved| moved.to == at(3)) && is_live(lease)
        };
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_secs(30)).await;
            println!(
                "{what} {:?}",
                leases
                    .iter()
                    .map(|l| {
                        let s = l.snapshot();
                        (s.state, s.why, s.moved.map(|m| m.to))
                    })
                    .take(2)
                    .collect::<Vec<_>>()
            );
        }
        wait(HOUR, &what, || leases.iter().all(there)).await;
        assert_eq!(client.rpm_limit(&at(3)), None, "{what}");
        drop(leases);
        assert!(hub.shutdown(Duration::from_secs(60)).await);
        test_bus::stop(servers).await;
    }
}
