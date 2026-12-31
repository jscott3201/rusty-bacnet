//! What a watch hub makes of a request its device leaves unanswered
//! (#3188): a silent device ([`device`]), a silent object ([`object`]), a
//! request too large for the device ([`size`]), or points it never answers
//! together ([`split`]). On paused time, with each of [`REQUESTS`].

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::time::Duration;

use bacnet_client::client::outcome::{Origin, Outcome, RequestRecord, Service};
use bacnet_client::client::{ClientOptions, outcome};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::Why;
use super::hub::{Lease, Phase, Reads, WatchOptions};
use super::origin_tests::Records;
use super::test_lab::{Lab, Lost, Place, RP, RPM, ai, bv};

mod alone;
mod anywhere;
mod back;
mod device;
mod first_reads;
mod gateway;
mod groups;
mod held_back;
mod notes;
mod object;
mod probes;
pub(super) mod random;
mod renewals;
mod size;
mod split;
mod starts;
mod subscribed;
mod turns;

/// An APDU timeout, in seconds, its retries, and where the device is.
type Requests = (u64, u8, Place);

/// The octets a path is set to where one is.
const SET: u16 = 1497;

/// What each claim is tested with: the lab's, a short pair without retries,
/// and the client's defaults, and those two for a device behind a router.
const REQUESTS: [Requests; 5] = [
    (1, 0, Place::Local),
    (3, 0, Place::Local),
    (6, 3, Place::Local),
    (3, 0, Place::Routed),
    (6, 3, Place::RoutedBy(SET)),
];

/// So many of those, the first, are for one on the client's own network.
const LOCAL: usize = 3;

/// Those without the lab's, for the claims that take an hour or more.
const LONG: [Requests; 4] = [REQUESTS[1], REQUESTS[2], REQUESTS[3], REQUESTS[4]];

/// The poll interval of these tests, the default.
const EVERY: Duration = Duration::from_secs(10);

/// How late the scheduler may look at what is due.
const TICK: Duration = Duration::from_millis(250);

/// A lab whose device holds AI 1 to the number asked for, and what its
/// client's requests do.
struct Case {
    lab: Lab,
    records: Records,
    /// One APDU timeout.
    one: Duration,
    /// A request and its retries, each a timeout.
    budget: Duration,
}

/// Points polled only.
fn polling() -> WatchOptions {
    WatchOptions {
        subscribe: false,
        ..WatchOptions::default()
    }
}

/// Points polled only, each of which has to start by itself, as it reads
/// state texts ([`Case::watch_texts`]).
fn texts() -> WatchOptions {
    WatchOptions {
        reads: Reads {
            state_texts: true,
            ..Reads::points()
        },
        ..polling()
    }
}

/// Points polled only, for two properties each, so 16 of them fill a
/// request.
fn values() -> WatchOptions {
    WatchOptions {
        reads: Reads::value(),
        ..polling()
    }
}

impl Case {
    async fn start(inputs: u32, options: WatchOptions, requests: Requests) -> Self {
        Self::start_paced(inputs, options, requests, 0).await
    }

    /// [`start`](Self::start), the client sending at most `per_second`
    /// requests a second; 0 is no limit.
    async fn start_paced(
        inputs: u32,
        options: WatchOptions,
        (timeout, retries, place): Requests,
        per_second: u32,
    ) -> Self {
        let one = Duration::from_secs(timeout);
        let requests = RequestSettings::new()
            .with_apdu_timeout(one)
            .with_apdu_retries(retries);
        let (sink, records) = outcome::channel(50_000);
        let client = ClientOptions::default().with_request_records(std::sync::Arc::new(sink));
        Self {
            lab: Lab::start_paced((inputs, place), options, client, (requests, per_second)).await,
            records,
            one,
            budget: one * (u32::from(retries) + 1),
        }
    }

    /// Whether the device is behind a router.
    fn is_routed(&self) -> bool {
        !self.lab.at.is_local()
    }

    /// How long the first request to a device that nobody has heard yet
    /// goes unanswered: behind a router it is sent once, and then as often
    /// as any other.
    fn first(&self) -> Duration {
        match self.is_routed() && self.budget > self.one {
            true => self.budget + self.one,
            false => self.budget,
        }
    }

    /// How long after an ask of what doesn't answer, sent once, the next
    /// goes, if it waits for `wait`: behind a router three times as long as
    /// the ask took, at the least.
    fn waits(&self, wait: Duration) -> Duration {
        match self.is_routed() {
            true => wait.max(3 * self.one),
            false => wait,
        }
    }

    /// The records of a request that has every attempt and no answer to
    /// any: how many, and the retries in each. Behind a router the hub
    /// itself repeats it.
    fn in_full(&self) -> (usize, u8) {
        let attempts = (self.budget.as_nanos() / self.one.as_nanos()) as usize;
        match self.is_routed() {
            true => (attempts, 0),
            false => (1, u8::try_from(attempts - 1).unwrap()),
        }
    }

    /// Leases on AI 1 to `inputs`, in order.
    fn watch(&self, inputs: u32) -> Vec<Lease> {
        let points = (1..=inputs).map(|n| (self.lab.object(ai(n)), super::PointOptions::default()));
        self.lab.hub.watch_all(points.collect()).unwrap()
    }

    /// Leases on the Binary Values `of` the device, in order, which have
    /// state texts.
    fn watch_texts(&self, of: RangeInclusive<u32>) -> Vec<Lease> {
        let points = of.map(|n| (self.lab.object(bv(n)), super::PointOptions::default()));
        self.lab.hub.watch_all(points.collect()).unwrap()
    }

    /// The reads' records since the last look: service, origin, retries and
    /// whether it timed out.
    fn reads(&mut self) -> Vec<Read> {
        let records = std::iter::from_fn(|| self.records.try_recv().ok());
        records.filter_map(|record| Read::of(&record)).collect()
    }

    /// The reads sent at or after `from`.
    fn sent(&self, from: Instant) -> usize {
        self.lab.sent(RPM, from) + self.lab.sent(RP, from)
    }

    /// The requests since `from` that cost a whole budget: every attempt of
    /// one was lost.
    fn budgets_lost(&self, from: Instant) -> usize {
        let lost = self.lab.lost(from);
        let tries = (self.budget.as_nanos() / self.one.as_nanos()) as usize;
        let runs = lost.chunk_by(|a, b| b.at - a.at == self.one && a.objects == b.objects);
        runs.filter(|run| run.len() == tries).count()
    }

    /// When each poll at or after `from` went: a ReadPropertyMultiple a
    /// second or more after the last.
    fn polls(&self, from: Instant) -> Vec<Instant> {
        let sent = self.lab.sent_at(RPM).into_iter();
        bursts(sent.filter(|at| *at >= from))
    }

    /// The same for a device read by ReadProperty: those it answered.
    fn polls_by_rp(&self, from: Instant) -> Vec<Instant> {
        let mut lost = self.lab.lost(from).into_iter().map(|lost| lost.at);
        let mut next = lost.next();
        let sent = self.lab.sent_at(RP).into_iter();
        bursts(sent.filter(|at| {
            let answered = next != Some(*at);
            if !answered {
                next = lost.next();
            }
            *at >= from && answered
        }))
    }
}

/// Past the first poll of a watch. That asks for the device's time of restart
/// too (#3233), which the lab's doesn't have, so the later ones don't: what
/// one of them loses says something of the points in it, and of its size.
async fn polled_once() {
    tokio::time::sleep(EVERY * 3 / 2).await;
}

/// The first of each run of `sent` less than a second apart.
fn bursts(sent: impl Iterator<Item = Instant>) -> Vec<Instant> {
    let mut first: Vec<Instant> = Vec::new();
    let mut last = None;
    for at in sent {
        if last.is_none_or(|last| at > last + Duration::from_secs(1)) {
            first.push(at);
        }
        last = Some(at);
    }
    first
}

/// A read as its record has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Read {
    service: u8,
    origin: Origin,
    retries: u8,
    timed_out: bool,
}

impl Read {
    fn of(record: &RequestRecord) -> Option<Self> {
        let service = match record.service {
            Service::Confirmed(ConfirmedServiceChoice::READ_PROPERTY) => RP,
            Service::Confirmed(ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE) => RPM,
            _ => return None,
        };
        Some(Self {
            service,
            origin: record.origin,
            retries: record.retries,
            timed_out: record.outcome == Outcome::Timeout,
        })
    }
}

/// Wait until `done`, looking every quarter second; past `within`, fail.
async fn wait(within: Duration, what: &str, done: impl Fn() -> bool) -> Duration {
    let from = Instant::now();
    while !done() {
        assert!(from.elapsed() <= within, "not within {within:?}: {what}");
        tokio::time::sleep(TICK).await;
    }
    from.elapsed()
}

/// Watch `leases` for `run`, looking every half second, which is less than
/// any wait too many takes: each is live all the while. The oldest any of
/// their values got.
async fn live(leases: &[&Lease], run: Duration) -> Duration {
    let until = Instant::now() + run;
    let mut oldest = Duration::ZERO;
    while Instant::now() < until {
        for lease in leases {
            let snapshot = lease.snapshot();
            assert_eq!(snapshot.state, Phase::Live, "{snapshot:?}");
            let read = snapshot.updated.expect("read once");
            oldest = oldest.max(read.elapsed());
        }
        tokio::time::sleep(2 * TICK).await;
    }
    oldest
}

/// The asks of silent objects from the first of `polls` to the last, and
/// checks them and the polls: one goes between two polls, for one object;
/// each fourth of an object as often as fits before the next poll and one
/// timeout more, and any other once; and a poll goes an interval after the
/// last, one timeout later at most where such a fourth went between them.
/// How many went, and in how many frames.
fn asks_between(case: &Case, polls: &[Instant]) -> (usize, usize) {
    let tries = (case.budget.as_nanos() / case.one.as_nanos()) as usize;
    let fits = ((EVERY.as_nanos() - 1) / case.one.as_nanos()) as usize + 1;
    let full = tries.min(fits);
    let lost = case.lab.lost(polls[0]);
    // The frames each object was sent, ask by ask.
    let mut asked: BTreeMap<ObjectIdentifier, Vec<usize>> = BTreeMap::new();
    let mut late = Vec::new();
    for two in polls.windows(2) {
        let lost: Vec<_> = lost
            .iter()
            .filter(|lost| two[0] <= lost.at && lost.at < two[1])
            .collect();
        let mut gap = EVERY;
        if let Some(first) = lost.first() {
            assert_eq!((first.service, first.objects.len()), (RP, 1));
            let same = |lost: &&Lost| (lost.service, &lost.objects) == (RP, &first.objects);
            assert!(lost.iter().all(same), "one object after a poll: {lost:?}");
            let repeats = lost.windows(2).all(|two| two[1].at - two[0].at == case.one);
            assert!(repeats, "one ask after a poll: {lost:?}");
            asked.entry(first.objects[0]).or_default().push(lost.len());
            if lost.len() > 1 {
                gap += case.one;
            }
        }
        if two[1] - two[0] > gap + TICK {
            late.push((two[1] - two[0], lost.len()));
        }
    }
    assert_eq!(late, [], "polls late, and the frames sent before them");
    for (object, frames) in &asked {
        // Which are the fourths, as the first in sight may be any.
        let fourth = (0..4).find(|first| {
            let expected = |at: usize| if at % 4 == *first { full } else { 1 };
            (0..frames.len()).all(|at| frames[at] == expected(at))
        });
        assert!(fourth.is_some(), "{object:?}: {frames:?}");
    }
    let asked = asked.values().flatten();
    (asked.clone().count(), asked.sum())
}

/// Whether `lease`'s point is unreachable, the device being there.
fn unanswered(lease: &Lease) -> bool {
    let snapshot = lease.snapshot();
    (snapshot.state, snapshot.why) == (Phase::Unreachable, Some(Why::Unanswered))
}

/// Every point is unreachable: all, or none, at any one look.
fn together(leases: &[Lease]) -> bool {
    let gone = leases.iter().filter(|lease| is_unreachable(lease)).count();
    assert!(gone == 0 || gone == leases.len(), "{gone} of them");
    gone > 0
}

fn is_live(lease: &Lease) -> bool {
    lease.snapshot().state == Phase::Live
}

fn is_unreachable(lease: &Lease) -> bool {
    lease.snapshot().state == Phase::Unreachable
}
