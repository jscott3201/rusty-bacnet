//! A device whose restart time moves by itself, as it works it out anew for
//! each answer: it tells of four restarts at most, and then of none until its
//! time stands.

use super::super::super::test_cases::by_case;
use super::calls::read_again;
use super::cues::are_about;
use super::*;

const HOUR: u64 = 3600;

/// How often the device is asked for its points, and with them for its time.
#[derive(Debug, Clone, Copy)]
struct Asked {
    /// Every so many seconds.
    every: u64,
    /// The host has the points read again so long after each second of those,
    /// so the next goes at once, and those after it count from there.
    called: Option<u64>,
}

const fn every(every: u64) -> Asked {
    let called = None;
    Asked { every, called }
}

/// Points of [`N`], whose time is what a function gives: by the seconds since
/// the start, and the requests that came until then.
struct Moving {
    asked: Asked,
    start: Instant,
    bench: Bench,
    told: Told,
}

impl Moving {
    /// Two points that are polled as `asked` says, or are subscribed and
    /// checked so if `checked`.
    async fn start(
        (asked, checked): (Asked, bool),
        by: By,
        mut gives: impl FnMut(u64, u64) -> u64 + Send + 'static,
    ) -> Self {
        let every = Duration::from_secs(asked.every);
        let options = WatchOptions {
            subscribe: checked,
            poll_every: every,
            poll_floor: Duration::from_secs(1),
            check_every: checked.then_some(every),
            ..options()
        };
        let unit = Unit::new(N).with(|unit| unit.steady = true);
        let bench = Bench::start(vec![unit], Some(N), options).await;
        let (start, mut requests) = (Instant::now(), 0);
        bench.meets(move |world, _| {
            requests += 1;
            let at = gives(start.elapsed().as_secs(), requests);
            world.unit(N).restarted = Some(Since::Seconds(at));
            true
        });
        bench.renews_together();
        let told = Told::new(&bench, by, 2);
        Self {
            asked,
            start,
            bench,
            told,
        }
    }

    /// Go on until `second` since the start.
    async fn until(&mut self, second: u64) {
        let left = |start: Instant| second.saturating_sub(start.elapsed().as_secs());
        if let Some(called) = self.asked.called {
            while left(self.start) >= called + self.asked.every {
                self.told.after(called).await;
                read_again(&self.told);
                self.told.after(self.asked.every).await;
            }
        }
        self.told.after(left(self.start)).await;
    }

    /// How often the device was asked for its time from `from` on.
    fn times(&self, from: Instant) -> usize {
        let sent = self.bench.sent(from).into_iter();
        sent.filter(|went| went.timed || went.asks.is_time())
            .count()
    }

    async fn stop(self) {
        drop(self.told);
        self.bench.stop().await;
    }
}

/// Acceptance: the time that a device gives is its clock. In an hour each point
/// is told of four restarts at most, and of none where the hub asks more often
/// than two times of one restart may differ by. Its points are subscribed
/// again no more often than that. From the fifth change on its time is asked
/// for once an hour. As it stands at last, a real restart is told as any.
async fn the_devices_clock_tells_four_at_most(asked: Asked) {
    let told = if asked.every < 5 { 0 } else { 4 };
    let stands = HOUR;
    let restarts = if told == 0 { HOUR + 100 } else { 4 * HOUR };
    let gives = move |at, _| match at {
        at if at < stands => at,
        at if at < restarts => stands,
        _ => restarts,
    };
    for by in By::BOTH {
        for checked in [false, true] {
            let what = format!("{by:?}, {asked:?}, checked: {checked}");
            let mut hour = Moving::start((asked, checked), by, gives).await;
            hour.until(stands - 1).await;
            hour.told.all_told(2, told);
            let subscribes = hour.bench.count(hour.start, is_subscribe);
            let renewals = usize::try_from(HOUR / 240).unwrap();
            let most = 2 * (1 + renewals + usize::try_from(told).unwrap());
            assert_eq!(subscribes > 0, checked, "{what}");
            assert!(subscribes <= most, "{what}: {subscribes}");
            let times = hour.times(hour.start);
            // The first, and the five that were another; with calls in turn,
            // every second one agrees with the one before.
            let few = match asked.called {
                Some(_) => 10..=11,
                None => 6..=6,
            };
            assert!(few.contains(&times) || told == 0, "{what}: {times}");
            hour.until(restarts - 1).await;
            hour.told.all_told(2, told);
            hour.until(restarts + 70).await;
            let last = hour.told.all_told(2, told + 1).unwrap();
            assert_eq!(last.told_by, ToldBy::Poll, "{what}");
            hour.stop().await;
        }
    }
}

const ASKED: [Asked; 6] = [
    every(1),
    every(4),
    every(5),
    every(10),
    every(60),
    Asked {
        every: 6,
        called: Some(4),
    },
];

by_case!(the_devices_clock_tells_four_at_most in ASKED:
    every_second,
    every_4,
    every_5,
    every_10,
    every_minute,
    every_4_and_6_in_turn,
);

/// Acceptance: a time that is a second off now and then, and one that drifts by
/// a second with each answer, tell of no restart in an hour, and subscribe
/// nothing again.
#[tokio::test(start_paused = true)]
async fn a_time_that_jitters_tells_nothing_in_an_hour() {
    for by in By::BOTH {
        for checked in [false, true] {
            for drifts in [false, true] {
                let what = format!("{by:?}, checked: {checked}, drifts: {drifts}");
                let gives = move |_, nth| if drifts { nth } else { 100 + nth * 7 % 3 };
                let mut hour = Moving::start((every(5), checked), by, gives).await;
                hour.until(HOUR).await;
                assert_eq!(hour.told.all_told(2, 0), None, "{what}");
                let subscribes = hour.bench.count(hour.start, is_subscribe);
                let renewals = usize::try_from(HOUR / 240).unwrap();
                assert!(subscribes <= 2 * (1 + renewals), "{what}: {subscribes}");
                assert!(hour.times(hour.start) >= 700, "{what}: it is asked for");
                hour.stop().await;
            }
        }
    }
}

/// Acceptance: a device that restarts every five minutes, polled or checked
/// each five seconds, tells of each.
#[tokio::test(start_paused = true)]
async fn restarts_five_minutes_apart_are_all_told() {
    for by in By::BOTH {
        for checked in [false, true] {
            let gives = |at, _| at / 300 * 300;
            let mut hour = Moving::start((every(5), checked), by, gives).await;
            hour.until(HOUR - 1).await;
            hour.told.all_told(2, 11);
            hour.stop().await;
        }
    }
}

/// Acceptance: every point is subscribed, no poll goes, and the time that the
/// device gives is its clock. One I-Am tells of four restarts, each found by the
/// read that the one before asked for, and the time is left out four minutes
/// after it. Then it is read once an hour, and no I-Am has it read or the points
/// subscribed again. A real restart is told once two of those agreed.
#[tokio::test(start_paused = true)]
async fn the_devices_clock_tells_four_after_one_announcement() {
    // When the clock stops moving the time, and the restart that is told.
    let (stands, restarts) = (150 * 60, 6 * HOUR);
    for (by, rpm) in [
        (By::Address, Rpm::Takes),
        (By::Instance, Rpm::Takes),
        (By::Address, Rpm::Refuses),
        (By::Instance, Rpm::Refuses),
    ] {
        let what = format!("{by:?}, {rpm:?}");
        let unit = Unit::new(N).with(|unit| unit.rpm = rpm);
        let bench = Bench::start(vec![unit], Some(N), options()).await;
        let start = Instant::now();
        bench.meets(move |world, _| {
            let at = match start.elapsed().as_secs() {
                at if at < stands => at,
                at if at < restarts => stands,
                _ => restarts,
            };
            world.unit(N).restarted = Some(Since::Seconds(at));
            true
        });
        let mut told = live(&bench, by, 2).await;
        told.after(55).await;
        let from = Instant::now();
        bench.announce(N);
        told.after(300).await;
        told.all_told(2, 4);
        let after = |went: Vec<Instant>| went.iter().map(|at| (*at - from).as_secs()).collect();
        let times = |bench: &Bench| -> Vec<u64> {
            let mut sent = bench.sent(from);
            sent.retain(|went| went.asks.is_time());
            after(sent.iter().map(|went| went.at).collect())
        };
        let first = times(&bench);
        are_about(&first, &[0, 60, 120, 180, 240], &what);
        // From here on only renewals, whatever says that it restarted. The
        // read goes without that too.
        let quiet = Instant::now();
        while start.elapsed().as_secs() < 2 * HOUR {
            bench.announce(N);
            told.after(60).await;
        }
        told.after(3 * HOUR).await;
        told.all_told(2, 4);
        let subscribes = bench.count(quiet, is_subscribe);
        let hours = usize::try_from(quiet.elapsed().as_secs() / 240).unwrap();
        assert!(subscribes <= 2 * (hours + 1), "{what}: {subscribes}");
        // The third of these is the first since the time stands, and the
        // fourth finds it again.
        let left_out = times(&bench);
        let hourly = [1, 2, 3, 4].map(|hour| 240 + hour * HOUR);
        are_about(&left_out[5..9], &hourly, &what);
        told.after(restarts + 5 - start.elapsed().as_secs()).await;
        bench.announce(N);
        told.after(400).await;
        let last = told.all_told(2, 5).unwrap();
        assert_eq!(last.told_by, ToldBy::IAm, "{what}");
        drop(told);
        bench.stop().await;
    }
}
