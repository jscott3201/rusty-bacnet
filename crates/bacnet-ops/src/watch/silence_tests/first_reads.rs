//! The first reads of points that are only polled, several in one request
//! (#3254): how many go, and what each point has of them. What follows one
//! that goes unanswered for a silent point is in [`search`], and for its size
//! or a silent device in [`unanswered`]; what the hub makes of the device
//! that answers is in [`whose`], and all of it at random in
//! [`random::together`](super::random).

use std::fmt;
use std::ops::RangeInclusive;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use tokio::time::Instant;

use super::super::hub::{Lease, Phase, Reads, WatchOptions};
use super::super::test_lab::{Noted, RP, RPM, SUBSCRIBE_COV, ai, object_at, settle};
use super::super::{Binding, Point, PointOptions, Why};
use super::size::{NAME, RIDERS, ROW};
use super::{
    Case, EVERY, REQUESTS, Requests, TICK, is_live, is_unreachable, polling, unanswered, wait,
};

mod meanwhile;
mod misses;
mod search;
mod support;
mod unanswered;
mod unserved;
mod whose;

/// The client's defaults: a timeout of 6 s, and three retries.
const DEFAULTS: Requests = REQUESTS[2];

/// A poll interval much longer than any start.
const SELDOM: Duration = Duration::from_secs(300);

const HOUR: Duration = Duration::from_secs(3600);

/// Points polled only, `every` so often, for their value and Status_Flags,
/// and for no more by their first read. So 16 of them fill a request.
fn two(every: Duration) -> WatchOptions {
    WatchOptions {
        reads: Reads {
            first: Vec::new(),
            name: false,
            ..Reads::value()
        },
        poll_every: every,
        ..polling()
    }
}

/// A read as it went on the link.
#[derive(Clone, PartialEq, Eq)]
struct Ask {
    at: Instant,
    service: u8,
    /// It asked which instance the device is,
    question: bool,
    /// or for its Device object by its own.
    device: bool,
    /// The Analog Inputs it asked for, in order.
    inputs: Vec<u32>,
    /// How many properties, for those.
    properties: usize,
    lost: bool,
}

/// `RPM ? 1 2 3 lost`, say: the service, the question, the inputs, and
/// whether it was lost.
impl fmt::Debug for Ask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.service == RPM { "RPM" } else { "RP" })?;
        if self.question {
            f.write_str(" ?")?;
        }
        if self.device {
            f.write_str(" device")?;
        }
        for input in &self.inputs {
            write!(f, " {input}")?;
        }
        f.write_str(if self.lost { " lost" } else { "" })
    }
}

impl Ask {
    fn of(read: &Noted) -> Self {
        let is_device = |object: &ObjectIdentifier| object.object_type() == ObjectType::DEVICE;
        let (device, inputs): (Vec<_>, Vec<_>) = read
            .objects
            .iter()
            .partition(|(object, _)| is_device(object));
        let wildcard = ObjectIdentifier::WILDCARD_INSTANCE;
        let mut device = device.iter().map(|(object, _)| object.instance_number());
        let question = device.clone().any(|of| of == wildcard);
        Self {
            at: read.at,
            service: read.service,
            question,
            device: device.any(|of| of != wildcard),
            inputs: inputs.iter().map(|(of, _)| of.instance_number()).collect(),
            properties: inputs.iter().map(|(_, asked)| asked).sum(),
            lost: read.lost,
        }
    }
}

/// `asks` as [`Ask`] shows them.
fn shown(asks: &[Ask]) -> Vec<String> {
    asks.iter().map(|ask| format!("{ask:?}")).collect()
}

/// A device and the points watched there, which are only polled.
struct Watched {
    case: Case,
    leases: Vec<Lease>,
    /// When the watch began.
    from: Instant,
}

impl Watched {
    /// Points on AI 1 to `points`, the client having heard nothing of the
    /// device but its row in the table. `set` says how that misbehaves.
    async fn new(
        points: u32,
        options: WatchOptions,
        requests: Requests,
        set: impl FnOnce(&Case),
    ) -> Self {
        Self::among((points, points), options, (requests, 0), set).await
    }

    /// The same for the first `points` of the device's `inputs`, the client
    /// sending so many requests a second at most.
    async fn among(
        (points, inputs): (u32, u32),
        options: WatchOptions,
        (requests, per_second): (Requests, u32),
        set: impl FnOnce(&Case),
    ) -> Self {
        let case = Case::start_paced(inputs, options, requests, per_second).await;
        case.lab.note_reads();
        set(&case);
        Self {
            leases: case.watch(points),
            case,
            from: Instant::now(),
        }
    }

    /// Watch the inputs `of` the device too.
    fn add(&mut self, of: RangeInclusive<u32>) {
        let object = |n| (self.case.lab.object(ai(n)), PointOptions::default());
        let more = self.case.lab.hub.watch_all(of.map(object).collect());
        self.leases.extend(more.unwrap());
    }

    /// The reads sent at or after `from`.
    fn asks(&self, from: Instant) -> Vec<Ask> {
        self.case.lab.reads(from).iter().map(Ask::of).collect()
    }

    /// The point on AI `input`.
    fn point(&self, input: u32) -> &Lease {
        &self.leases[input as usize - 1]
    }

    /// Whether the points on each of `inputs` are live.
    fn live(&self, inputs: impl IntoIterator<Item = u32>) -> bool {
        inputs.into_iter().all(|input| is_live(self.point(input)))
    }

    async fn stop(self) {
        drop(self.leases);
        self.case.lab.stop().await;
    }
}

/// The reads of a watch's start, and then of its first poll: so many of
/// each, for 50 points of a healthy device.
async fn start_and_poll(reads: Reads, requests: Requests) -> (Vec<Ask>, Vec<Ask>) {
    let options = WatchOptions { reads, ..polling() };
    let watched = Watched::new(50, options, requests, |_| {}).await;
    settle().await;
    assert!(watched.live(1..=50), "{requests:?}");
    let start = watched.asks(watched.from);
    let polled = Instant::now();
    tokio::time::sleep(EVERY).await;
    let poll = watched.asks(polled);
    watched.stop().await;
    (start, poll)
}

/// 500 points of a healthy device take a request for each group too: 32 for
/// two properties of each, and 167 for ten.
#[tokio::test(start_paused = true)]
async fn five_hundred_points_take_a_request_for_each_group() {
    let two = two(SELDOM);
    let ten = WatchOptions {
        reads: Reads::points(),
        ..two.clone()
    };
    for (options, count) in [(two, 32), (ten, 167)] {
        let options = WatchOptions {
            max_points: 1_000,
            ..options
        };
        let watched = Watched::new(500, options, REQUESTS[1], |_| {}).await;
        settle().await;
        assert!(watched.live(1..=500));
        assert_eq!(watched.asks(watched.from).len(), count);
        watched.stop().await;
    }
}

/// 50 points of a healthy device have their first values after as many
/// requests as one poll of them takes, and the same ones, but that each asks
/// which device answers it, where a poll asks once. Where the first read asks
/// for more than a poll, they are those of a poll of rows as large.
#[tokio::test(start_paused = true)]
async fn first_reads_take_the_requests_of_a_poll() {
    let reads = |object: &[PropertyIdentifier], first: &[PropertyIdentifier]| Reads {
        object: object.to_vec(),
        first: first.to_vec(),
        ..Reads::points()
    };
    let four = [
        PropertyIdentifier::PRESENT_VALUE,
        PropertyIdentifier::STATUS_FLAGS,
        PropertyIdentifier::UNITS,
        PropertyIdentifier::OBJECT_NAME,
    ];
    for requests in REQUESTS {
        for (reads, count) in [
            (reads(&four[..2], &[]), 4),
            (Reads::points(), 17),
            (reads(&four, &[]), 7),
        ] {
            let (start, poll) = start_and_poll(reads, requests).await;
            assert_eq!(start.len(), count, "{requests:?}: {start:?}");
            let asked = |asks: &[Ask]| -> Vec<_> {
                let asks = asks.iter();
                asks.map(|a| (a.service, a.inputs.clone(), a.properties))
                    .collect()
            };
            assert_eq!(asked(&start), asked(&poll), "{requests:?}");
            assert!(start.iter().all(|ask| ask.question), "{start:?}");
        }
        // The same rows, the poll's shorter.
        let (rows, _) = start_and_poll(reads(&four, &[]), requests).await;
        for reads in [reads(&four[..2], &four[2..]), Reads::value()] {
            let (start, poll) = start_and_poll(reads, requests).await;
            assert_eq!(shown(&start), shown(&rows), "{requests:?}");
            assert_eq!(poll.len(), 4, "{requests:?}: {poll:?}");
        }
    }
}

/// What a point says: its rows, and the error of each without a value, its
/// state, source and why, and what is known of its COV.
fn said(lease: &Lease) -> String {
    let s = lease.snapshot();
    let rows: Vec<_> = s.rows.iter().map(|(p, v)| (*p, v.as_ref().err())).collect();
    let how = (s.state, s.source, s.via, s.why, s.note, s.cov);
    format!("{rows:?} {how:?}")
}

/// What `points` say on a device that `set` changes, `then` after they
/// started together, and the same after each started by itself, as none of
/// the others waited then. The table has the instance that each follows at the
/// device's address as it is watched, if that is on the client's network.
async fn together_and_alone(
    (requests, then): (Requests, Duration),
    options: WatchOptions,
    set: &impl AsyncFn(&Case),
    points: &[Point],
) -> [Vec<String>; 2] {
    let mut results = [Vec::new(), Vec::new()];
    for (alone, result) in results.iter_mut().enumerate() {
        let case = Case::start(3, options.clone(), requests).await;
        case.lab.note_reads();
        set(&case).await;
        let from = Instant::now();
        let (hub, low) = (&case.lab.hub, case.lab.client.low_level());
        let mut leases = Vec::new();
        for point in points {
            if let (Some(instance), true) = (point.device.instance(), case.lab.at.is_local()) {
                low.add_device(instance, &[2]).await.unwrap();
            }
            leases.push(hub.watch(point.clone()).unwrap());
            if alone == 1 {
                tokio::time::sleep(EVERY / 2).await;
            }
        }
        // A following point's place is settled first.
        tokio::time::sleep(EVERY / 2).await;
        let asks: Vec<Ask> = case.lab.reads(from).iter().map(Ask::of).collect();
        let mut of_points = asks.iter().map(|ask| ask.inputs.len()).filter(|n| *n > 0);
        assert_eq!(of_points.next() > Some(1), alone == 0, "{asks:?}");
        tokio::time::sleep(then).await;
        *result = leases.iter().map(said).collect();
        drop(leases);
        settle().await;
        case.lab.stop().await;
    }
    results
}

/// An object the device doesn't have, a property it doesn't know, watched or
/// only read first, and healthy points around them: each says what it says
/// from a start of its own, and the errors are those rows' alone.
#[tokio::test(start_paused = true)]
async fn each_point_has_its_own_result() {
    for requests in REQUESTS {
        for reads in [Reads::points(), Reads::value()] {
            let options = WatchOptions {
                reads,
                poll_every: SELDOM,
                ..polling()
            };
            let object = |n| object_at(&requests.2.address(), ai(n));
            let unknown = Point {
                watched: super::super::Watched::Property {
                    property: PropertyIdentifier::RELINQUISH_DEFAULT,
                    index: None,
                },
                ..object(2)
            };
            let points = [object(1), object(99), unknown, object(2), object(3)];
            let run = together_and_alone(
                (requests, Duration::ZERO),
                options,
                &async |_: &Case| {},
                &points,
            );
            let [together, alone] = run.await;
            assert_eq!(together, alone, "{requests:?}");
            let live = |said: &&String| said.contains("Live");
            assert_eq!(together.iter().filter(live).count(), 5, "{together:?}");
            let missing = &together[1];
            assert!(missing.contains("UNKNOWN_OBJECT"), "{missing}");
            assert!(together[2].contains("UNKNOWN_PROPERTY"), "{together:?}");
        }
    }
}

/// Points added beside others that are polled: one request reads them all,
/// it asks for no other, and the polls of the others go when they would have
/// gone.
#[tokio::test(start_paused = true)]
async fn new_points_leave_the_polls_of_the_others() {
    for requests in REQUESTS {
        let what = format!("{requests:?}");
        let mut watched = Watched::among((20, 36), two(EVERY), (requests, 0), |_| {}).await;
        tokio::time::sleep(3 * EVERY + EVERY / 2).await;
        let added = Instant::now();
        watched.add(21..=36);
        settle().await;
        let new: Vec<u32> = (21..=36).collect();
        let asks = watched.asks(added);
        assert_eq!(asks.len(), 1, "{what}: {asks:?}");
        assert_eq!(asks[0].inputs, new, "{what}");
        assert!(watched.live(1..=36), "{what}");
        tokio::time::sleep(5 * EVERY).await;
        let polls = watched.asks(watched.from + TICK).into_iter();
        let polls = polls
            .filter(|ask| ask.inputs.contains(&1))
            .map(|ask| ask.at);
        for (n, at) in (1..).zip(polls) {
            let due = watched.from + n * EVERY;
            assert!(at.duration_since(due) <= 2 * TICK, "{what}: poll {n}");
        }
        watched.stop().await;
    }
}

/// A device that refuses ReadPropertyMultiple: what its first contact sends.
/// One that says it doesn't know the service has its points start singly at
/// once; one that refuses it another way is asked once more without the
/// question which instance it is, which may be why. Once it is known, the
/// points start as they do by themselves, no request more.
#[tokio::test(start_paused = true)]
async fn a_device_that_refuses_the_service_is_asked_at_most_twice_more() {
    use crate::device::test_bus::failure::Failure;
    use bacnet_types::enums::RejectReason;
    let single = |input: u32| vec![format!("RP {input}"); 2];
    for requests in REQUESTS {
        for (failure, first) in [
            (
                Failure::Reject(RejectReason::UNRECOGNIZED_SERVICE),
                vec!["RPM ? 1 2 3", "RPM 1"],
            ),
            (
                Failure::Reject(RejectReason::OTHER),
                vec!["RPM ? 1 2 3", "RPM 1 2 3"],
            ),
        ] {
            let refuses = |case: &Case| {
                *case.lab.quirks.rpm_above.lock().unwrap() = Some((0, failure));
            };
            let mut watched = Watched::among((3, 6), two(SELDOM), (requests, 0), refuses).await;
            settle().await;
            assert!(watched.live(1..=3), "{requests:?}");
            let first = first.into_iter().map(String::from);
            let all: Vec<String> = first.chain((1..=3).flat_map(single)).collect();
            assert_eq!(shown(&watched.asks(watched.from)), all, "{failure:?}");
            // Known now: neither the service nor the question is tried.
            let known = Instant::now();
            watched.add(4..=6);
            settle().await;
            assert!(watched.live(1..=6), "{requests:?}");
            let singly: Vec<String> = (4..=6).flat_map(single).collect();
            assert_eq!(shown(&watched.asks(known)), singly, "{failure:?}");
            watched.stop().await;
        }
    }
}

/// A device that fails a request for several points as a whole, or can't
/// send an answer that large: every point is read all the same, by itself or
/// a row at a time, and none is unreachable or without the reason it has.
#[tokio::test(start_paused = true)]
async fn a_request_that_fails_as_a_whole_costs_no_point_its_value() {
    use crate::device::test_bus::failure::Failure;
    use bacnet_types::enums::AbortReason;
    let too_large = Failure::Abort(AbortReason::SEGMENTATION_NOT_SUPPORTED);
    for requests in REQUESTS {
        for (failure, asks) in [
            (
                Failure::UNKNOWN_OBJECT,
                vec!["RPM ? 1 2 3", "RPM 1 2 3", "RPM 1", "RPM 2", "RPM 3"],
            ),
            (too_large, vec!["RPM ? 1 2 3", "RPM ? 1", "RPM 2", "RPM 3"]),
        ] {
            let fails = |case: &Case| {
                *case.lab.quirks.rpm_above.lock().unwrap() = Some((NAME + ROW, failure));
            };
            let watched = Watched::new(3, two(SELDOM), requests, fails).await;
            settle().await;
            assert_eq!(shown(&watched.asks(watched.from)), asks, "{failure:?}");
            for lease in &watched.leases {
                let snapshot = lease.snapshot();
                assert_eq!(snapshot.why, Some(Why::PollOnly), "{failure:?}");
                assert_eq!(snapshot.state, Phase::Live, "{failure:?}");
            }
            watched.stop().await;
        }
    }
}

/// Points that subscribe start one at a time, a read and a subscription
/// each. Those that don't get a place under the cap share a request.
#[tokio::test(start_paused = true)]
async fn points_that_subscribe_start_by_themselves() {
    for requests in REQUESTS {
        for (cap, subscribed) in [(None, 5), (Some(2), 2)] {
            let options = WatchOptions {
                subscribe: true,
                max_subscriptions: cap,
                ..two(SELDOM)
            };
            let watched = Watched::new(5, options, requests, |_| {}).await;
            settle().await;
            // The first asks which device it is, and that one's restarts are
            // looked for.
            let expected = match cap {
                None => "RPM 1, RP ?, RPM 2, RPM 3, RPM 4, RPM 5, RP device",
                Some(_) => "RPM 1, RP ?, RPM 2, RPM ? 3 4 5, RP device",
            };
            let asks = shown(&watched.asks(watched.from)).join(", ");
            assert_eq!(asks, expected, "{requests:?} {cap:?}");
            let sent = watched.case.lab.sent(SUBSCRIBE_COV, watched.from);
            assert_eq!(sent, subscribed, "{requests:?} {cap:?}");
            let capped = |lease: &&Lease| lease.snapshot().why == Some(Why::Capped);
            let count = watched.leases.iter().filter(capped).count();
            assert_eq!(count, 5 - subscribed, "{requests:?}");
            watched.stop().await;
        }
    }
}

/// A device without COV refuses the subscription of the first point. The
/// others, which won't be subscribed then, share a request.
#[tokio::test(start_paused = true)]
async fn points_of_a_device_without_cov_share_a_request() {
    for requests in REQUESTS {
        let options = WatchOptions {
            subscribe: true,
            ..two(SELDOM)
        };
        let refuses = |case: &Case| case.lab.quirks.refuse_cov.store(true, Ordering::Relaxed);
        let watched = Watched::new(5, options, requests, refuses).await;
        settle().await;
        let asks = watched.asks(watched.from);
        assert_eq!(shown(&asks), ["RPM 1", "RPM ? 2 3 4 5"], "{requests:?}");
        for lease in &watched.leases {
            let snapshot = lease.snapshot();
            assert!(
                matches!(snapshot.why, Some(Why::Refused(_))),
                "{snapshot:?}"
            );
        }
        watched.stop().await;
    }
}

/// A watch that ends while the request with its first read is out: nothing of
/// the answer is told of it, and the others of the request have theirs. The
/// same if it is alone in that request.
#[tokio::test(start_paused = true)]
async fn a_point_dropped_meanwhile_gets_nothing() {
    for requests in REQUESTS {
        let late = |case: &Case| case.lab.quirks.late.lock().unwrap().all = case.one / 2;
        let mut watched = Watched::among((4, 5), two(SELDOM), (requests, 0), late).await;
        settle().await;
        for (n, dropped) in [(1, 1), (2, 3)] {
            let dropped = watched.leases.remove(dropped);
            let mut samples = dropped.samples();
            let shared = std::sync::Arc::clone(&dropped.shared);
            drop(dropped);
            tokio::time::sleep(watched.case.one).await;
            assert!(watched.leases.iter().all(is_live), "{requests:?}");
            assert_eq!(shared.lock().snapshot.updated, None, "{requests:?}");
            assert!(samples.try_next().is_none(), "{requests:?}");
            assert_eq!(watched.asks(watched.from).len(), n, "{requests:?}");
            watched.add(5..=5);
            settle().await;
        }
        watched.stop().await;
    }
}
