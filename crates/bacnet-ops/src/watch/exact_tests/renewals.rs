//! Whose answer lets the renewals of an instance's subscriptions go, once one
//! of them went unanswered (#3241). Each scheduler at an address has a doubt
//! of its own: so another instance that is silent makes no renewal here late,
//! and one that answers lets none go to the silent one.

use std::ops::Range;

use super::super::hub::{Backoff, Source};
use super::super::test_lab::ai;
use super::bench::{World, point_of};
use super::beside::SILENT;
use super::in_turn::notifies;
use super::subscribed::{RENEWS, is_subscribe, subscribed};
use super::*;

/// How long after the last one a renewal goes that waits for an answer: for
/// three quarters of its margin of a minute longer than one that doesn't.
const IN_DOUBT: u64 = RENEWS + 45;

/// The Analog Inputs that are points of [`SILENT`].
const ITS_INPUTS: Range<u32> = 11..15;

/// Four points each of [`N`] and of [`SILENT`], both of which a gateway
/// answers for. They subscribe 20 s apart from the start on, and each is
/// renewed [`RENEWS`] after that.
struct Two {
    bench: Bench,
    start: Instant,
    here: Seen,
    silent: Seen,
}

impl Two {
    async fn start(options: WatchOptions) -> Self {
        let gateway = Unit::new(N).with(|unit| {
            unit.also = BTreeSet::from([SILENT]);
            // They would all name the first.
            unit.notifies = false;
            unit.steady = true;
        });
        let bench = Bench::start(vec![gateway], Some(N), options).await;
        bench.renews_together();
        let start = Instant::now();
        let (mut here, mut silent) = (Vec::new(), Vec::new());
        for (input, its) in (1..).zip(ITS_INPUTS) {
            here.push(bench.hub.watch(point_of(Some(N), ai(input))).unwrap());
            silent.push(bench.hub.watch(point_of(Some(SILENT), ai(its))).unwrap());
            after(20).await;
        }
        let two = Self {
            bench,
            start,
            here: Seen::new(here),
            silent: Seen::new(silent),
        };
        assert!(subscribed(&two.here) && subscribed(&two.silent));
        two
    }

    /// From here on nothing that is for [`SILENT`] is answered.
    fn falls_silent(&self) {
        let its: BTreeSet<u32> = processes(&self.silent).collect();
        self.bench.meets(move |_, asks| match asks {
            Asks::Proof(of) | Asks::Batch(Some(of), _) => *of != SILENT,
            Asks::Subscribe(process) | Asks::Cancel(process) => !its.contains(process),
            Asks::Value(object, _) => !ITS_INPUTS.contains(&object.instance_number()),
            _ => true,
        });
    }

    async fn until(&mut self, seconds: u64) {
        tokio::time::sleep_until(self.start + Duration::from_secs(seconds)).await;
        self.here.look();
        self.silent.look();
    }

    /// How long after the one before it each renewal of the points of `seen`
    /// went, one list for each point.
    fn apart(&self, seen: &Seen) -> Vec<Vec<u64>> {
        let sent = self.bench.sent(self.start);
        let of = |process| {
            let its = sent
                .iter()
                .filter(|went| went.asks == Asks::Subscribe(process));
            let at: Vec<Instant> = its.map(|went| went.at).collect();
            let apart = at.windows(2).map(|two| (two[1] - two[0]).as_secs());
            apart.collect()
        };
        processes(seen).map(of).collect()
    }

    async fn stop(self) {
        drop((self.here, self.silent));
        self.bench.stop().await;
    }
}

fn processes(seen: &Seen) -> impl Iterator<Item = u32> {
    seen.leases.iter().map(|lease| lease.shared.process)
}

/// No check reads, so that a renewal finds the silence, and one a minute, so
/// that a poll does.
fn checks() -> [WatchOptions; 2] {
    [None, Some(Duration::from_secs(60))].map(|check_every| WatchOptions {
        check_every,
        ..options()
    })
}

/// One instance is silent for an hour. The renewals of the other go as often
/// as without that, but for the second that a probe holds the gate.
#[tokio::test(start_paused = true)]
async fn renewals_keep_their_pace_beside_a_silent_instance() {
    for options in checks() {
        let mut two = Two::start(options).await;
        two.until(100).await;
        two.falls_silent();
        two.until(3_700).await;
        for apart in two.apart(&two.here) {
            assert!(apart.len() >= 14, "{apart:?}");
            let on_time = |apart: &u64| (RENEWS..=RENEWS + 1).contains(apart);
            assert!(apart.iter().all(on_time), "{apart:?}");
        }
        assert!(subscribed(&two.here), "{:?}", two.here.told());
        assert!(!two.silent.leases.iter().any(is_live));
        two.stop().await;
    }
}

/// The renewals of a silent instance wait for as long as they may, while the
/// device answers all that is asked for the other one: its check reads, its
/// renewals and the proof after those, and a cancel. It announces the other
/// one again and again too, and sends notifications for the silent one's
/// points that name the other.
#[tokio::test(start_paused = true)]
async fn no_word_of_another_lets_the_renewals_of_a_silent_instance_go() {
    for options in checks() {
        let polled = options.check_every.is_some();
        let mut two = Two::start(options).await;
        two.until(100).await;
        two.falls_silent();
        // The first renewal is lost, unless a poll was before.
        two.until(250).await;
        drop((two.here.leases.pop(), two.here.samples.pop()));
        for seconds in (255..360).step_by(5) {
            two.bench.announce(N);
            for lease in &two.silent.leases {
                notifies(&two.bench, lease, N);
            }
            two.until(seconds).await;
        }
        let first = if polled { IN_DOUBT } else { RENEWS };
        let expected = [first, IN_DOUBT, IN_DOUBT, IN_DOUBT];
        assert_eq!(two.apart(&two.silent), expected.map(|apart| vec![apart]));
        let sent = two.bench.sent(two.start);
        let taken = |went: &&Went| matches!(went.asks, Asks::Cancel(_)) && !went.lost;
        assert_eq!(sent.iter().filter(taken).count(), 1);
        assert!(subscribed(&two.here));
        two.stop().await;
    }
}

/// The silent instance is back while three of its renewals wait, or are due
/// soon. They go with the next probe, whether that proves it or something
/// answers that doesn't say which it is. No subscription ends but that of the
/// renewal that was lost.
#[tokio::test(start_paused = true)]
async fn its_own_answer_lets_the_renewals_go() {
    for unclear in [false, true] {
        let options = WatchOptions {
            poll_backoff: Backoff::fixed(Duration::from_secs(10)),
            ..options()
        };
        let mut two = Two::start(options).await;
        two.until(100).await;
        two.falls_silent();
        // They are due at 240, 260, 280 and 300 s.
        two.until(285).await;
        assert_eq!(
            two.apart(&two.silent),
            [vec![RENEWS], vec![], vec![], vec![]]
        );
        two.bench.world(|world| world.unit(N).unclear = unclear);
        two.bench.meets(|_, _| true);
        two.until(302).await;
        let apart = two.apart(&two.silent);
        let [_, second, third, last] = &apart[..] else {
            panic!("{apart:?}");
        };
        assert_eq!(last, &[RENEWS], "{unclear}: on time");
        assert!(
            second[0] < IN_DOUBT - 5 && third[0] < IN_DOUBT - 25,
            "{unclear}: {apart:?}"
        );
        two.until(320).await;
        for lease in &two.silent.leases[1..] {
            assert_eq!(lease.snapshot().source, Some(Source::Cov), "{unclear}");
        }
        two.stop().await;
    }
}

/// How the device answers after a lost renewal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answers {
    /// To a read of the point alone, whose renewal it was, which has no proof.
    Alone,
    /// To the cancel of its subscription, as the point is let go of. No point
    /// is polled then, so nothing else is asked.
    Cancel,
}

/// One renewal is lost, of four that are due together. The others go with the
/// device's next answer, a second later, as they do for points that name no
/// instance, though that answer proves nothing.
#[tokio::test(start_paused = true)]
async fn one_lost_renewal_holds_the_others_up_until_the_next_answer() {
    for instance in [None, Some(N)] {
        for answers in [Answers::Alone, Answers::Cancel] {
            let bench = Bench::start(vec![Unit::new(N)], Some(N), options()).await;
            bench.renews_together();
            let start = Instant::now();
            let mut seen = Seen::new(bench.watch_of(instance, 4));
            seen.after(5).await;
            let mut lost = false;
            bench.meets(move |_: &mut World, asks| {
                let goes = lost || !is_subscribe(asks);
                lost |= !goes;
                goes
            });
            tokio::time::sleep_until(start + Duration::from_millis(RENEWS * 1_000 + 500)).await;
            if answers == Answers::Cancel {
                let first = bench.sent(start + Duration::from_secs(RENEWS)).remove(0);
                let its = |lease: &Lease| Asks::Subscribe(lease.shared.process) == first.asks;
                let at = seen.leases.iter().position(its).unwrap();
                drop((seen.leases.remove(at), seen.samples.remove(at)));
            }
            seen.after(60).await;
            let sent = bench.sent(start + Duration::from_secs(5));
            let renewed = sent.iter().filter(|went| is_subscribe(&went.asks));
            let renewed: Vec<u64> = renewed.map(|went| (went.at - start).as_secs()).collect();
            let next = RENEWS + 1;
            assert_eq!(
                renewed,
                [RENEWS, next, next, next],
                "{instance:?} {answers:?}"
            );
            let alone = sent.iter().any(|went| matches!(went.asks, Asks::Value(..)));
            assert_eq!(alone, answers == Answers::Alone);
            drop(seen);
            bench.stop().await;
        }
    }
}
