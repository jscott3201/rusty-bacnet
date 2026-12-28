//! Several devices behind one router at random (#3188): each may fall
//! silent, lose requests, hold an object that never answers or get slow, and
//! the client may forget the ways there, or the routers refuse the network
//! for a while, as an application's own requests and units go there too. A
//! device that answers is never taken for a silent one, and its values stay
//! as fresh as the turns on the path explain.

use std::ops::Range;

use bacnet_types::request_settings::RequestSettings;

use super::super::super::PointOptions;
use super::super::super::test_lab::RP;
use super::super::super::test_site::{Site, point, station};
use super::*;
use crate::limits::RequestLimits;

const SEEDS: Range<u64> = 0..5;

/// What one device does in a phase.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Fault {
    /// It answers.
    None,
    /// It answers nothing.
    Dies,
    /// It leaves so many requests unanswered.
    Loses(usize),
    /// This input of it never answers.
    Object(u32),
    /// It needs one and a half timeouts for each answer.
    Slow,
    /// It refuses new subscriptions and renewals.
    Refuses,
}

impl Fault {
    fn draw(rng: &mut Rng, inputs: u32, retries: u8) -> Self {
        match rng.below(12) {
            0..=2 => Self::Dies,
            3 => Self::Loses(1 + rng.below(6)),
            4 | 5 => Self::Object(1 + rng.below(inputs as usize) as u32),
            6 if retries > 0 => Self::Slow,
            7 => Self::Refuses,
            _ => Self::None,
        }
    }

    fn start(&self, site: &Site, n: u8, one: Duration) {
        site.device(n, |device| {
            (device.silent, device.late) = (false, Duration::ZERO);
            (device.loses, device.refuses_cov) = Default::default();
            match *self {
                Self::None => {}
                Self::Dies => device.silent = true,
                Self::Loses(next) => device.loses.next = next,
                Self::Object(input) => device.loses.objects.push(ai(input)),
                Self::Slow => device.late = one * 3 / 2,
                Self::Refuses => device.refuses_cov = true,
            }
        });
    }
}

/// The application's own requests to the devices: one by one, or in units,
/// `every` so often, each `takes` as long. None waits for longer than the
/// path's order explains.
async fn own_requests(site: &Site, seed: u64, devices: u8, most: Duration) {
    let mut rng = Rng::new(seed, 0x0077_0000);
    let every = Duration::from_secs(2 + rng.below(40) as u64);
    let (unit, limits) = (rng.chance(50), site.client.limits());
    loop {
        tokio::time::sleep(every).await;
        let device = station(1 + rng.below(usize::from(devices)) as u8);
        let asked = Instant::now();
        let request = async {
            let turn = limits.turn(&device).await.unwrap();
            let waited = asked.elapsed();
            assert!(waited <= most, "seed {seed}: {waited:?}, a unit's {unit}");
            tokio::time::sleep(Duration::from_millis(200)).await;
            drop(turn);
        };
        match unit {
            true => limits.together(&device, 10 * MINUTE, request).await,
            false => request.await,
        }
    }
}

async fn run((seed, last): Run) {
    // Not the runs the same seeds make elsewhere.
    let mut rng = Rng::new(seed, 0x0207_7E12_0000);
    let (timeout, retries, _) = REQUESTS[1 + rng.below(LOCAL - 1)];
    let one = Duration::from_secs(timeout);
    let budget = one * (u32::from(retries) + 1);
    let every = EVERY * [1, 1, 3][rng.below(3)];
    let subscribe = rng.chance(40);
    let (devices, inputs) = (2 + rng.below(5) as u8, 1 + rng.below(3) as u32);
    let options = WatchOptions {
        subscribe,
        silent_after: 1 + u8::try_from(rng.below(2)).unwrap(),
        poll_every: every,
        check_every: rng.chance(50).then_some(every.max(MINUTE)),
        ..values()
    };
    let requests = RequestSettings::new()
        .with_apdu_timeout(one)
        .with_apdu_retries(retries);
    let rate = [0, 0, 10][rng.below(3)];
    let what = format!(
        "routed seed {seed}: {timeout} s, {retries} retries, {devices} devices, {inputs} points \
         each, every {every:?}, subscribing {subscribe}, rate {rate}, silent after {}, checks {:?}",
        options.silent_after, options.check_every
    );
    let site = Site::start(devices, options, requests, RequestLimits::new(rate)).await;
    let all = u32::from(devices);
    // Each other request there holds the path up for a budget at the most,
    // and each device is asked by the hub, and once by the application.
    let turn = budget + 2 * one;
    let busy = rng.chance(66);
    let own = async {
        match busy {
            true => own_requests(&site, seed, devices, turn * (2 * all + 2)).await,
            false => std::future::pending().await,
        }
    };
    let began = Instant::now();
    let watched = async {
        let mut leases: Vec<Vec<Lease>> = Vec::new();
        for phase in 0..=last {
            let mut faults: Vec<Fault> = (0..devices)
                .map(|_| Fault::draw(&mut rng, inputs, retries))
                .collect();
            // One slow device leaves the others some of the path.
            let mut slow = faults.iter_mut().filter(|fault| **fault == Fault::Slow);
            slow.next();
            slow.for_each(|fault| *fault = Fault::None);
            let cut = phase > 0 && rng.chance(15);
            let lasts = rng.time(30);
            let what = format!("{what}; phase {phase}: {faults:?}, cut {cut}, for {lasts:?}");
            println!("{what}");
            for (n, fault) in (1..).zip(&faults) {
                fault.start(&site, n, one);
            }
            site.devices.lock().unwrap().cut = cut;
            if leases.is_empty() {
                let of = |n| {
                    let points =
                        (1..=inputs).map(|input| (point(n, input), PointOptions::default()));
                    site.hub.watch_all(points.collect()).unwrap()
                };
                leases = (1..=devices).map(of).collect();
            }
            let until = Instant::now() + lasts;
            while Instant::now() < until {
                for (fault, leases) in faults.iter().zip(&leases) {
                    // One that answers everything keeps its state.
                    let answers = matches!(fault, Fault::None | Fault::Refuses) && !cut;
                    let told = |lease: &&Lease| lease.snapshot().updated.is_some();
                    if phase == 0 || !answers || !leases.iter().all(|lease| told(&lease)) {
                        continue;
                    }
                    for lease in leases {
                        let snapshot = lease.snapshot();
                        assert_eq!(snapshot.state, Phase::Live, "{what}: {snapshot:?}");
                    }
                }
                // Not before each was asked for something: until then nobody
                // but the client knows a way there.
                let asked = |n| site.sent(began).iter().any(|sent| sent.to == n);
                if rng.chance(1) && (1..=devices).all(asked) {
                    site.forget().await;
                }
                if rng.chance(1) {
                    let n = 1 + rng.below(usize::from(devices)) as u8;
                    site.announce(n).await;
                }
                tokio::time::sleep(LOOKS).await;
            }

            // All answer again.
            for n in 1..=devices {
                Fault::None.start(&site, n, one);
            }
            site.devices.lock().unwrap().cut = false;
            let healed = Instant::now();
            // A wait of a minute, or three times a whole budget, and then
            // each point in its turn: asked, started and subscribed.
            let points = all * inputs;
            let within = 3 * budget + 2 * MINUTE + (every + 4 * one) * (points + 2);
            let read = |lease: &Lease| {
                let snapshot = lease.snapshot();
                let polled = snapshot.source == Some(Source::Poll);
                snapshot.state == Phase::Live && (!polled || snapshot.updated >= Some(healed))
            };
            // One sent before that may be found unanswered yet.
            let known = || healed.elapsed() > one + SECOND;
            while !known() || !leases.iter().flatten().all(read) {
                let states = || -> Vec<_> {
                    let snapshots = leases.iter().flatten().map(Lease::snapshot);
                    snapshots
                        .map(|s| (s.state, s.source, s.why, s.note))
                        .collect()
                };
                assert!(
                    healed.elapsed() <= within,
                    "{what}: not back within {within:?}: {:?}",
                    states()
                );
                tokio::time::sleep(TICK).await;
            }
            // Nothing is asked in vain any more, and all values stay fresh.
            let from = Instant::now();
            let good = MINUTE + rng.time(20);
            let mut subscribed = vec![from; points as usize];
            while from.elapsed() < good {
                for (lease, subscribed) in leases.iter().flatten().zip(&mut subscribed) {
                    let snapshot = lease.snapshot();
                    assert_eq!(snapshot.state, Phase::Live, "{what}: {snapshot:?}");
                    if snapshot.source == Some(Source::Cov) {
                        *subscribed = Instant::now();
                        continue;
                    }
                    let age = snapshot.updated.unwrap().max(*subscribed).elapsed();
                    assert!(age <= every + SECOND, "{what}: {age:?} old: {snapshot:?}");
                }
                tokio::time::sleep(4 * TICK).await;
            }
            let lost = site.sent(from).iter().filter(|sent| sent.lost).count();
            assert_eq!(lost, 0, "{what}: healed");
        }
        drop(leases);
        tokio::time::sleep(MINUTE).await;
    };
    tokio::select! {
        () = watched => {}
        () = own => {}
    }
    for n in 1..=devices {
        assert_eq!(site.held(n), 0, "{what}: device {n} holds a subscription");
    }
    let asked = site.sent(Instant::now() - MINUTE);
    assert!(asked.iter().all(|sent| sent.service != RP), "{what}");
    site.stop().await;
}

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn whatever_devices_behind_a_router_do_those_that_answer_stay_live() {
    passes(runs(&[], SEEDS, 3), run);
}
