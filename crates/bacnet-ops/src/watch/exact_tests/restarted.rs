//! A device that restarts (#3233): each of its points is told once, with a
//! count and the time that the device gives, and those it was subscribed for
//! are subscribed again. The [`bench`](super::bench) plays the devices for the
//! points that name their address alone as well: here [`By::Address`].

use std::collections::BTreeMap;

use bacnet_types::primitives::{BACnetTimeStamp, ObjectIdentifier};

use super::bench::{Cov, Rpm, Since, World, point_of};
use super::subscribed::is_subscribe;
use super::*;
use crate::watch::stream_tests::ready;
use crate::watch::test_lab::{ai, oid};
use crate::watch::{Restarted, State, ToldBy, Update, Via, Watch};

mod calls;
mod cues;
mod learnt;
mod moving;
mod no_device;
mod polled;
mod refused;
mod unnamed;

/// What the points name of their device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    /// Its address.
    Address,
    /// The instance [`N`] at its address.
    Instance,
}

impl By {
    const BOTH: [Self; 2] = [Self::Address, Self::Instance];

    fn instance(self) -> Option<u32> {
        (self == Self::Instance).then_some(N)
    }

    /// Whether `went` is a poll of its points in one request, which says which
    /// device answers.
    fn is_poll(self, went: &Went) -> bool {
        let device = match self {
            Self::Address => ObjectIdentifier::WILDCARD_INSTANCE,
            Self::Instance => N,
        };
        matches!(&went.asks, Asks::Batch(Some(asked), _) if *asked == device) && went.asks.reads()
    }
}

/// A device that says it restarted `times` times.
fn booted(times: u16) -> Unit {
    Unit::new(N).with(|unit| unit.restarted = Some(Since::Number(times)))
}

/// Device [`N`] restarts: it says so when it is asked, and has forgotten the
/// subscriptions it had.
fn restart(world: &mut World) {
    let unit = world.unit(N);
    let Some(Since::Number(times)) = unit.restarted else {
        panic!("it counts its restarts: {:?}", unit.restarted);
    };
    unit.restarted = Some(Since::Number(times + 1));
    world.held.clear();
}

/// A watch of AI 1 to `inputs`, and all it was told, each as it came.
struct Told {
    watch: Watch,
    updates: Vec<(Instant, Update)>,
}

impl Told {
    fn new(bench: &Bench, by: By, inputs: u32) -> Self {
        let points = (1..=inputs).map(|input| point_of(by.instance(), ai(input)));
        Self {
            watch: bench.hub.stream(points).unwrap(),
            updates: Vec::new(),
        }
    }

    /// Let `seconds` go by, taking each update as it comes.
    async fn after(&mut self, seconds: u64) {
        for _ in 0..seconds * 10 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            while let Some(update) = ready(&mut self.watch) {
                self.updates.push((Instant::now(), update));
            }
        }
    }

    /// The updates that came from `from` on.
    fn since(&self, from: Instant) -> usize {
        let updates = self.updates.iter();
        updates.filter(|(at, _)| *at >= from).count()
    }

    /// The last each input was told, in their order.
    fn last(&self) -> Vec<&Update> {
        let updates = self.updates.iter().map(|(_, update)| update);
        let last: BTreeMap<_, _> = updates.map(|update| (input(update), update)).collect();
        last.into_values().collect()
    }

    fn all_are(&self, is: impl Fn(&State) -> bool) -> bool {
        self.last().iter().all(|update| is(&update.state))
    }

    /// The restarts each input was told of, by the updates whose count isn't
    /// the one of the update before, with when they came.
    fn restarts(&self) -> BTreeMap<u32, Vec<(Instant, Restarted)>> {
        let mut told: BTreeMap<u32, Vec<(Instant, Restarted)>> = BTreeMap::new();
        for (at, update) in &self.updates {
            let told = told.entry(input(update)).or_default();
            let before = told.last().map(|(_, before)| before);
            match &update.restarted {
                Some(now) if before.is_none_or(|before| before.count != now.count) => {
                    told.push((*at, now.clone()));
                }
                now => assert_eq!(now.as_ref(), before, "one restart, told alike"),
            }
        }
        told
    }

    /// Each of the `inputs` was told of so many restarts, one by one, and the
    /// last of them as this gives.
    #[track_caller]
    fn all_told(&self, inputs: u32, count: u64) -> Option<Restarted> {
        let told = self.restarts();
        assert!(told.keys().copied().eq(1..=inputs), "{told:?}");
        for told in told.values() {
            let counts = told.iter().map(|(_, restarted)| restarted.count);
            assert!(counts.eq(1..=count), "{told:?}");
        }
        let last = told[&1].last().map(|(_, last)| last.clone());
        for told in told.values() {
            assert_eq!(told.last().map(|(_, last)| last), last.as_ref());
        }
        last
    }
}

/// Which AI `update` is of.
fn input(update: &Update) -> u32 {
    update.point.object.instance_number()
}

fn is_subscribed(state: &State) -> bool {
    *state == State::Subscribed
}

fn is_polled(state: &State) -> bool {
    matches!(state, State::Polled { .. })
}

/// A watch of points that are all polled, and were twice.
async fn polled(bench: &Bench, by: By, inputs: u32) -> Told {
    let mut told = Told::new(bench, by, inputs);
    told.after(25).await;
    assert!(told.all_are(is_polled), "{:?}", told.last());
    told
}

/// The device is asked nothing from here on but what the test looks at: its
/// points' renewals are far off.
async fn live(bench: &Bench, by: By, inputs: u32) -> Told {
    bench.renews_together();
    let mut told = Told::new(bench, by, inputs);
    told.after(5).await;
    assert!(told.all_are(is_subscribed), "{:?}", told.last());
    told
}

/// How a device says that it restarted, or may have.
#[derive(Debug, Clone, Copy)]
enum Says {
    IAm,
    Restarted,
}

impl Says {
    fn told_by(self) -> ToldBy {
        match self {
            Self::IAm => ToldBy::IAm,
            Self::Restarted => ToldBy::RestartNotification,
        }
    }

    /// Device [`N`] says so, or another in its name.
    fn send(self, bench: &Bench) {
        match self {
            Self::IAm => bench.announce(N),
            Self::Restarted => {
                let device = oid(bacnet_types::enums::ObjectType::DEVICE, N);
                bench.world(|world| world.note(0, 0, device));
                bench.notify();
            }
        }
    }
}

/// Acceptance: a subscribed device restarts and says so. Each of its points
/// has one update that tells of it, with the time that the device gives and
/// what made the hub look, and is subscribed again once.
#[tokio::test(start_paused = true)]
async fn an_announced_restart_is_told_once_to_each_subscribed_point() {
    for by in By::BOTH {
        for says in [Says::IAm, Says::Restarted] {
            let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
            let mut told = live(&bench, by, 3).await;
            told.after(60).await;
            assert_eq!(told.all_told(3, 0), None, "the first time only teaches it");
            let from = Instant::now();
            bench.world(restart);
            says.send(&bench);
            told.after(60).await;
            let restarted = told.all_told(3, 1).unwrap();
            assert_eq!(restarted.told_by, says.told_by(), "{by:?}");
            assert_eq!(restarted.at, BACnetTimeStamp::SequenceNumber(2));
            assert_eq!(bench.count(from, is_subscribe), 3, "{by:?}, {says:?}");
            assert!(told.all_are(is_subscribed), "{:?}", told.last());
            // It says so again, and is the same.
            says.send(&bench);
            told.after(200).await;
            told.all_told(3, 1);
            drop(told);
            bench.stop().await;
        }
    }
}

/// Acceptance: a device that restarts ten seconds after its first
/// subscription and says so is subscribed again when the thirty seconds
/// between two subscriptions are over, and not at the renewal. Its points are
/// told as soon as the time was read.
#[tokio::test(start_paused = true)]
async fn a_restart_within_the_pause_subscribes_again_when_it_ends() {
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
        let from = Instant::now();
        let mut told = live(&bench, by, 3).await;
        let subscribes = |from| {
            let mut sent = bench.sent(from);
            sent.retain(|went| is_subscribe(&went.asks));
            sent
        };
        let first = subscribes(from)[0].at;
        told.after(5).await;
        let restarted = Instant::now();
        bench.world(restart);
        Says::IAm.send(&bench);
        told.after(60).await;
        told.all_told(3, 1);
        let ten = Duration::from_secs(10);
        for told in told.restarts().values() {
            assert!(told[0].0 - restarted <= ten + Duration::from_secs(1));
        }
        let again = subscribes(restarted);
        assert_eq!(again.len(), 3, "{by:?}: {again:?}");
        let pause = again[0].at - first;
        let thirty = Duration::from_secs(30);
        assert!((thirty..=thirty + Duration::from_secs(1)).contains(&pause));
        assert!(told.all_are(is_subscribed), "{:?}", told.last());
        drop(told);
        bench.stop().await;
    }
}

/// A point that the restart left to subscribe again, and that is polled for
/// good before the pause is over, as its notifications can't be told from
/// another device's: it stays polled.
#[tokio::test(start_paused = true)]
async fn a_point_polled_for_good_in_the_pause_is_not_subscribed_again() {
    let gateway = booted(1).with(|unit| unit.also = BTreeSet::from([OTHER]));
    let bench = Bench::start(vec![gateway], Some(N), options()).await;
    let mut told = live(&bench, By::Address, 2).await;
    told.after(5).await;
    let restarted = Instant::now();
    bench.world(|world| {
        // It keeps its subscriptions, so that it has something to send.
        world.unit(N).restarted = Some(Since::Number(2));
        world.unit(N).sender = OTHER;
    });
    Says::IAm.send(&bench);
    told.after(11).await;
    told.all_told(2, 1);
    bench.notify();
    told.after(5).await;
    let polled = |state: &State| {
        let why = Why::ForeignSender { sender: OTHER };
        *state == State::Polled { why }
    };
    assert!(told.all_are(polled), "{:?}", told.last());
    assert!(
        restarted.elapsed() < Duration::from_secs(20),
        "in the pause"
    );
    told.after(60).await;
    assert_eq!(bench.count(restarted, is_subscribe), 0);
    assert!(told.all_are(polled), "{:?}", told.last());
    drop(told);
    bench.stop().await;
}

/// A device had no room for the subscriptions of its points, which are polled
/// and wait to be tried again. As it restarts it has, and they are tried with
/// those that it lost.
#[tokio::test(start_paused = true)]
async fn points_polled_after_a_failure_are_subscribed_at_a_restart() {
    for by in By::BOTH {
        let unit = booted(1).with(|unit| unit.cov = Cov::Full);
        let bench = Bench::start(vec![unit], Some(N), options()).await;
        let mut told = Told::new(&bench, by, 2);
        told.after(45).await;
        assert!(told.all_are(is_polled), "{by:?}: {:?}", told.last());
        bench.world(|world| world.unit(N).cov = Cov::Takes);
        let from = Instant::now();
        told.after(20).await;
        assert_eq!(bench.count(from, is_subscribe), 0, "{by:?}: not tried yet");
        bench.world(restart);
        told.after(12).await;
        told.all_told(2, 1);
        assert_eq!(bench.count(from, is_subscribe), 2, "{by:?}");
        assert!(told.all_are(is_subscribed), "{by:?}: {:?}", told.last());
        drop(told);
        bench.stop().await;
    }
}

/// A point that is let go while it waits for its turn to be subscribed again:
/// the device may have kept the subscription that it had, so that is
/// cancelled.
#[tokio::test(start_paused = true)]
async fn a_point_let_go_before_it_is_subscribed_again_is_cancelled() {
    for by in By::BOTH {
        // By ReadProperty its points start one after another.
        let unit = booted(1).with(|unit| unit.rpm = Rpm::Refuses);
        let bench = Bench::start(vec![unit], Some(N), options()).await;
        let mut told = live(&bench, by, 3).await;
        told.after(60).await;
        let from = Instant::now();
        bench.world(|world| world.unit(N).restarted = Some(Since::Number(2)));
        bench.announce(N);
        bench.meets(|world, _| {
            world.turn.late = Duration::from_millis(500);
            true
        });
        let starts = |asks: &Asks| !asks.inputs().is_empty() || is_subscribe(asks);
        while bench.count(from, starts) == 0 {
            told.after(1).await;
        }
        let gone = point_of(by.instance(), ai(3));
        assert_eq!(told.watch.control().remove([&gone]).unwrap(), 1);
        told.after(30).await;
        assert_eq!(bench.count(from, is_subscribe), 2, "{by:?}");
        let cancels = |asks: &Asks| matches!(asks, Asks::Cancel(_));
        assert_eq!(bench.count(from, cancels), 1, "{by:?}");
        let held = bench.world(|world| world.held.values().map(|held| held.0).collect::<Vec<_>>());
        assert!(!held.contains(&ai(3)), "{by:?}: {held:?}");
        drop(told);
        bench.stop().await;
    }
}

/// A restart is found in the pause after the first subscriptions, and the
/// device is off before that is over: nothing is subscribed until it is back.
#[tokio::test(start_paused = true)]
async fn a_silent_device_is_subscribed_again_as_it_is_back() {
    let checked = WatchOptions {
        check_every: Some(Duration::from_secs(5)),
        poll_every: Duration::from_secs(5),
        poll_floor: Duration::from_secs(1),
        ..options()
    };
    for by in By::BOTH {
        let unit = booted(1).with(|unit| unit.steady = true);
        let bench = Bench::start(vec![unit], Some(N), checked.clone()).await;
        bench.renews_together();
        let mut told = Told::new(&bench, by, 2);
        told.after(3).await;
        bench.world(restart);
        told.after(6).await;
        told.all_told(2, 1);
        let from = Instant::now();
        bench.world(|world| world.put(None));
        told.after(120).await;
        assert!(!told.all_are(is_subscribed), "{by:?}: {:?}", told.last());
        assert_eq!(bench.count(from, is_subscribe), 0, "{by:?}");
        bench.world(|world| world.put(Some(N)));
        told.after(90).await;
        assert_eq!(bench.count(from, is_subscribe), 2, "{by:?}");
        assert!(told.all_are(is_subscribed), "{by:?}: {:?}", told.last());
        drop(told);
        bench.stop().await;
    }
}

/// The device restarts while another is at its address: its points are given
/// up then and told nothing. The time it had before is kept, so they are told
/// once it is back.
#[tokio::test(start_paused = true)]
async fn a_restart_while_another_device_was_there_is_told_when_it_is_back() {
    for by in By::BOTH {
        let units = vec![booted(1), Unit::new(OTHER)];
        let bench = Bench::start(units, Some(N), options()).await;
        let mut told = live(&bench, by, 2).await;
        told.after(60).await;
        bench.world(|world| {
            restart(world);
            world.put(Some(OTHER));
        });
        bench.announce(OTHER);
        told.after(300).await;
        assert!(!told.all_are(is_subscribed), "{:?}", told.last());
        assert_eq!(told.all_told(2, 0), None, "{by:?}");
        bench.world(|world| world.put(Some(N)));
        bench.announce(N);
        told.after(120).await;
        assert!(told.all_are(is_subscribed), "{:?}", told.last());
        let restarted = told.all_told(2, 1).unwrap();
        assert_eq!(restarted.at, BACnetTimeStamp::SequenceNumber(2), "{by:?}");
        drop(told);
        bench.stop().await;
    }
}

/// Acceptance: two devices answer in turn at the address, 20 s each, and the
/// points name that alone. Each has a time of its own, and neither restarts:
/// no point is told of any in an hour, whether the devices give the time in
/// polls or alone, and whether they announce themselves or not.
#[tokio::test(start_paused = true)]
async fn two_devices_in_turn_at_an_address_tell_of_no_restart() {
    let kinds = [
        (Rpm::Takes, false),
        (Rpm::Takes, true),
        (Rpm::Refuses, false),
    ];
    for (rpm, unnamed) in kinds {
        for announce in [false, true] {
            let what = format!("{rpm:?}, unnamed: {unnamed}, announce: {announce}");
            let other = Unit::new(OTHER).with(|unit| unit.restarted = Some(Since::Number(7)));
            let units = [booted(1), other].map(|unit| {
                unit.with(|unit| (unit.rpm, unit.unnamed, unit.steady) = (rpm, unnamed, true))
            });
            let every = WatchOptions {
                poll_every: Duration::from_secs(5),
                poll_floor: Duration::from_secs(1),
                ..polls()
            };
            let bench = Bench::start(units.to_vec(), Some(N), every).await;
            let from = Instant::now();
            let mut told = Told::new(&bench, By::Address, 2);
            for there in [N, OTHER].repeat(90) {
                bench.world(|world| world.put(Some(there)));
                if announce {
                    bench.announce(there);
                }
                told.after(20).await;
            }
            assert_eq!(told.all_told(2, 0), None, "{what}");
            // Where neither polls nor the devices name the second one, it is
            // asked for nothing by its instance.
            let sent = bench.sent(from);
            let gave = |of| {
                let mut sent = sent.iter().filter(|went| went.to == Some(of));
                sent.any(|went| went.timed || went.asks.is_time())
            };
            let named = announce || (rpm == Rpm::Takes && !unnamed);
            assert_eq!((gave(N), gave(OTHER)), (true, named), "{what}");
            drop(told);
            bench.stop().await;
        }
    }
}

/// Octets that are no time tell that it changed, as they always did: the
/// points are subscribed again. There is no time to tell them of.
#[tokio::test(start_paused = true)]
async fn octets_that_are_no_time_subscribe_again_and_tell_nothing() {
    for by in By::BOTH {
        let unit = Unit::new(N).with(|unit| unit.restarted = Some(Since::Unsigned(1)));
        let bench = Bench::start(vec![unit], Some(N), options()).await;
        let mut told = live(&bench, by, 2).await;
        told.after(60).await;
        let from = Instant::now();
        bench.world(|world| {
            world.unit(N).restarted = Some(Since::Unsigned(2));
            world.held.clear();
        });
        Says::IAm.send(&bench);
        told.after(30).await;
        assert_eq!(bench.count(from, is_subscribe), 2, "{by:?}");
        assert_eq!(told.all_told(2, 0), None);
        drop(told);
        bench.stop().await;
    }
}

/// The restart stays in each update after the one that told of it, whatever
/// brought that: a check read, a notification or a poll. So it is the count
/// that tells a new one.
#[tokio::test(start_paused = true)]
async fn a_restart_stays_in_each_later_update() {
    let stays = |told: &Told, from: Instant, via: Via| {
        let later = told.updates.iter().filter(|(at, _)| *at > from);
        let later: Vec<_> = later.map(|(_, update)| update).collect();
        for input in 1..=2 {
            let mut brought = later.iter().filter(|update| update.via == Some(via));
            assert!(
                brought.any(|update| self::input(update) == input),
                "{later:?}"
            );
        }
        for update in later {
            assert_eq!(update.restarted.as_ref().map(|told| told.count), Some(1));
        }
    };
    for by in By::BOTH {
        let bench = Bench::start(vec![booted(1)], Some(N), options()).await;
        let mut told = live(&bench, by, 2).await;
        bench.world(restart);
        Says::IAm.send(&bench);
        told.after(60).await;
        told.all_told(2, 1);
        let from = Instant::now();
        calls::read_again(&told);
        told.after(3).await;
        stays(&told, from, Via::Check);
        let from = Instant::now();
        bench.notify();
        told.after(3).await;
        stays(&told, from, Via::Notification);
        // Another watch of the points comes to know the last one too.
        let mut second = Told::new(&bench, by, 2);
        second.after(3).await;
        second.all_told(2, 1);
        drop((told, second));
        bench.stop().await;

        let bench = Bench::start(vec![booted(1)], Some(N), polls()).await;
        let mut told = polled(&bench, by, 2).await;
        bench.world(restart);
        told.after(15).await;
        told.all_told(2, 1);
        let from = Instant::now();
        told.after(30).await;
        stays(&told, from, Via::Poll);
        drop(told);
        bench.stop().await;
    }
}
