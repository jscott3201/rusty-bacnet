//! A device that doesn't say which instance it is when a watch hub asks it
//! by the wildcard instance (#2833): one that refuses the question has it no
//! more for an hour, by the address's mark; one that answers it with an
//! error that may pass is asked again alone, less and less often, and never
//! costs a request a poll. A following point waits for the name. On paused
//! time, against the lab device.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_client::client::ClientOptions;
use bacnet_types::enums::{AbortReason, ErrorClass, ErrorCode, RejectReason};
use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::hub::*;
use super::support::{NameAnswer, refuses_wildcard};
use super::takeover_tests::{present, set, wait_for};
use super::test_lab::{
    LAB, Lab, Place, READ_PROPERTY, RPM, SUBSCRIBE_COV, ai, lab_at, object, settle,
};
use super::*;
use crate::device::test_bus::failure::Failure;

/// The APDU timeouts, in seconds, and the retries: a short pair without
/// retries, and the client's defaults.
pub(super) const REQUESTS: [(u64, u8); 2] = [(3, 0), (6, 3)];

/// [`REQUESTS`] to a device on the client's network, and to one behind a
/// router, where each request takes its turn on the path (#3188).
pub(super) const PLACED: [((u64, u8), Place); 4] = [
    (REQUESTS[0], Place::Local),
    (REQUESTS[1], Place::Local),
    (REQUESTS[0], Place::Routed),
    (REQUESTS[1], Place::Routed),
];

/// The poll interval, the default, which the first wait is too.
pub(super) const EVERY: Duration = Duration::from_secs(10);

pub(super) const HOUR: Duration = Duration::from_secs(3600);

/// How late a question may go beside the polls, or the scheduler look.
pub(super) const LATE: Duration = Duration::from_millis(500);

/// The answers that fail the question, each with whether it refuses it.
pub(super) const KINDS: [(Failure, bool); 10] = [
    (Failure::UNKNOWN_OBJECT, true),
    (
        Failure::Error(ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY),
        true,
    ),
    (Failure::Reject(RejectReason::OTHER), true),
    (Failure::Reject(RejectReason::UNRECOGNIZED_SERVICE), true),
    (Failure::Reject(RejectReason::BUFFER_OVERFLOW), false),
    (
        Failure::Error(ErrorClass::RESOURCES, ErrorCode::OTHER),
        false,
    ),
    (
        Failure::Error(ErrorClass::SERVICES, ErrorCode::OTHER),
        false,
    ),
    (Failure::Error(ErrorClass::DEVICE, ErrorCode::OTHER), false),
    (Failure::BUSY, false),
    (
        Failure::Abort(AbortReason::SEGMENTATION_NOT_SUPPORTED),
        false,
    ),
];

/// The lab device on the client's network, its requests sent so.
pub(super) async fn start(options: WatchOptions, requests: (u64, u8)) -> Lab {
    start_at(options, (requests, Place::Local)).await
}

/// [`start`], the device at `place`.
pub(super) async fn start_at(
    options: WatchOptions,
    ((timeout, retries), place): ((u64, u8), Place),
) -> Lab {
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_secs(timeout))
        .with_apdu_retries(retries);
    let mut lab = Lab::start_holding((3, place), options, ClientOptions::default(), requests).await;
    lab.rest();
    lab
}

/// [`start`], and nothing names the device at the address.
async fn nameless(options: WatchOptions, requests: (u64, u8)) -> Lab {
    let lab = start(options, requests).await;
    lab.client.low_level().clear_devices().await;
    lab
}

pub(super) fn polling() -> WatchOptions {
    WatchOptions {
        subscribe: false,
        ..WatchOptions::default()
    }
}

/// AI `n` of the lab device, wherever that is.
pub(super) fn following(n: u32) -> Point {
    Point {
        device: Binding::Follows {
            instance: LAB,
            network: None,
        },
        ..object(ai(n))
    }
}

/// The device fails the question so, alone and in a poll.
pub(super) fn fails(lab: &Lab, how: Option<Failure>) {
    lab.unnamed(|unnamed| (unnamed.alone, unnamed.polls) = (how, how));
}

/// How long after `from` the device had the question, alone or not.
pub(super) fn asked(lab: &Lab, from: Instant) -> Vec<Duration> {
    let (alone, polls) = lab.asked(from);
    let mut asked = [alone, polls].concat();
    asked.sort();
    asked.into_iter().map(|at| at - from).collect()
}

/// `asked` are as many as `wanted`, each that long after the watch started,
/// or a tick earlier for each wait before it, or up to `late` later, and a
/// tick more for each before it.
pub(super) fn within(asked: &[Duration], wanted: &[Duration], late: Duration, what: &str) {
    let near = |(before, (asked, wanted)): (usize, (&Duration, &Duration))| {
        let ticks = LATE / 2 * u32::try_from(before).unwrap();
        *asked + ticks >= *wanted && *asked <= *wanted + late + ticks
    };
    assert!(
        asked.len() == wanted.len() && asked.iter().zip(wanted).enumerate().all(near),
        "{what}: asked at {asked:?}, not {wanted:?}"
    );
}

/// [`within`] one of the tests' polls: where one is due before the question
/// would be over, that goes in the gap after it.
fn as_wanted(asked: &[Duration], wanted: &[Duration], what: &str) {
    within(asked, wanted, EVERY + LATE, what);
}

pub(super) fn waits_for_its_name(lease: &Lease) -> bool {
    let snapshot = lease.snapshot();
    (snapshot.state, snapshot.why) == (Phase::Unreachable, Some(Why::Unconfirmed))
}

/// A device short of resources as following points start: they aren't
/// confirmed, and nothing is subscribed. It is asked again after the first
/// wait, no more than once for both points, and by then it says which it
/// is: both start, without a new watch.
#[tokio::test(start_paused = true)]
async fn a_device_that_aborted_the_question_is_confirmed_at_a_later_one() {
    for requests in PLACED {
        let lab = start_at(WatchOptions::default(), requests).await;
        fails(&lab, Some(Failure::BUSY));
        let from = Instant::now();
        let leases = [1, 2].map(|n| lab.hub.watch(following(n)).unwrap());
        tokio::time::sleep(Duration::from_secs(5)).await;
        for lease in &leases {
            assert!(waits_for_its_name(lease), "{:?}", lease.snapshot());
            assert!(present(lease).is_none());
        }
        assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0);
        assert!(!lab.client.wildcard_refused(&lab.at));
        fails(&lab, None);
        tokio::time::sleep(EVERY / 2 + 2 * LATE).await;
        for lease in &leases {
            let snapshot = lease.snapshot();
            assert_eq!((snapshot.state, snapshot.why), (Phase::Live, None));
            assert_eq!(snapshot.source, Some(Source::Cov));
            assert_eq!(lease.shared.confirmed(), Some(LAB));
        }
        set(&lab, 66.0).await;
        wait_for(&leases[0], |_| present(&leases[0]) == Some(66.0)).await;
        tokio::time::sleep(HOUR).await;
        let wanted = [Duration::ZERO, EVERY];
        as_wanted(&asked(&lab, from), &wanted, &format!("{requests:?}"));
        drop(leases);
        lab.stop().await;
    }
}

/// The same for a pinned point of a device nothing names: it is polled all
/// the while, and confirmed at the later question.
#[tokio::test(start_paused = true)]
async fn a_pinned_point_is_polled_until_its_device_says_its_name() {
    for requests in REQUESTS {
        let lab = nameless(polling(), requests).await;
        fails(&lab, Some(Failure::BUSY));
        let lease = lab.hub.watch(object(ai(1))).unwrap();
        tokio::time::sleep(Duration::from_secs(25)).await;
        assert_eq!(lease.snapshot().state, Phase::Live);
        assert_eq!(lease.shared.confirmed(), None);
        fails(&lab, None);
        tokio::time::sleep(EVERY).await;
        assert_eq!(lease.shared.confirmed(), Some(LAB), "{requests:?}");
        // From here its polls ask it, each.
        let from = Instant::now();
        tokio::time::sleep(EVERY * 6).await;
        assert_eq!(lab.asked(from).1.len(), 6);
        assert_eq!(lab.sent(RPM, from), 6);
        drop(lease);
        lab.stop().await;
    }
}

/// A device that has no object by the wildcard instance, watched by a
/// following point: it has the question once, no more within the hour, and
/// once after it, in each hour. Once it takes the wildcard instance, the
/// question after that hour confirms it, and the point starts.
#[tokio::test(start_paused = true)]
async fn a_refused_question_goes_once_an_hour_for_a_following_point() {
    for requests in PLACED {
        let lab = start_at(WatchOptions::default(), requests).await;
        fails(&lab, Some(Failure::UNKNOWN_OBJECT));
        let from = Instant::now();
        let lease = lab.hub.watch(following(1)).unwrap();
        settle().await;
        assert!(lab.client.wildcard_refused(&lab.at));
        tokio::time::sleep(HOUR - Duration::from_secs(1)).await;
        as_wanted(&asked(&lab, from), &[Duration::ZERO], "within the hour");
        let sent = lab.services().len();
        assert!(waits_for_its_name(&lease));
        tokio::time::sleep(HOUR).await;
        let hours = [Duration::ZERO, HOUR];
        as_wanted(&asked(&lab, from), &hours, "in two hours");
        assert_eq!(lab.services().len(), sent + 1, "nothing else goes");
        assert!(waits_for_its_name(&lease));
        fails(&lab, None);
        tokio::time::sleep(EVERY).await;
        assert_eq!(lease.snapshot().state, Phase::Live, "{requests:?}");
        assert_eq!(lease.shared.confirmed(), Some(LAB));
        drop(lease);
        lab.stop().await;
    }
}

/// The same device, polled: its polls leave the question out for an hour.
/// The first one after it has it again, and no other in the next hour. One
/// that takes the wildcard instance by then is confirmed, and asked in each
/// poll. Whether the row alone fails or the whole request, which goes again
/// without it, after it went without the time of restart.
#[tokio::test(start_paused = true)]
async fn a_refused_question_rides_in_one_poll_an_hour() {
    let refusal = (ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT);
    for (requests, whole) in REQUESTS.into_iter().flat_map(|r| [(r, false), (r, true)]) {
        let what = format!("{requests:?}, whole {whole}");
        let lab = nameless(polling(), requests).await;
        lab.unnamed(|unnamed| {
            unnamed.alone = Some(Failure::UNKNOWN_OBJECT);
            unnamed.row = (!whole).then_some(refusal);
            unnamed.polls = whole.then_some(Failure::UNKNOWN_OBJECT);
        });
        let from = Instant::now();
        let lease = lab.hub.watch(object(ai(1))).unwrap();
        tokio::time::sleep(HOUR + EVERY * 3).await;
        // Alone, as nothing names it, and then in a poll.
        let again = 2 * usize::from(whole);
        let wanted = [Duration::ZERO, HOUR, HOUR];
        as_wanted(&asked(&lab, from), &wanted[..2 + again / 2], &what);
        let polls = 360 + 3 + again;
        assert!(
            (polls - 1..=polls + 1).contains(&(lab.sent(RPM, from) - 1)),
            "{what}: {} polls",
            lab.sent(RPM, from)
        );
        assert_eq!(lease.snapshot().state, Phase::Live);
        assert_eq!(lease.shared.confirmed(), None);
        lab.unnamed(|unnamed| *unnamed = Default::default());
        let from = Instant::now();
        tokio::time::sleep(HOUR + EVERY).await;
        assert_eq!(lease.shared.confirmed(), Some(LAB), "{what}");
        let asked = asked(&lab, from);
        assert!((3..=6).contains(&asked.len()), "{what}: {asked:?}");
        drop(lease);
        lab.stop().await;
    }
}

/// A device whose polls can't ask it, read by ReadProperty or subscribed
/// alone: with no name known, the question goes alone once the hour is
/// over, once.
#[tokio::test(start_paused = true)]
async fn a_refused_question_goes_alone_after_the_hour_where_no_poll_asks() {
    for (requests, subscribe) in REQUESTS.into_iter().flat_map(|r| [(r, false), (r, true)]) {
        let options = WatchOptions {
            subscribe,
            poll_every: EVERY * 6,
            reads: Reads::value(),
            ..WatchOptions::default()
        };
        let lab = nameless(options, requests).await;
        lab.quirks.refuse_rpm.store(!subscribe, Ordering::Relaxed);
        fails(&lab, Some(Failure::UNKNOWN_OBJECT));
        let from = Instant::now();
        let lease = lab.hub.watch(object(ai(1))).unwrap();
        tokio::time::sleep(HOUR + EVERY * 7).await;
        let what = format!("{requests:?}, subscribed {subscribe}");
        as_wanted(&asked(&lab, from), &[Duration::ZERO, HOUR], &what);
        assert_eq!(lease.shared.confirmed(), None);
        fails(&lab, None);
        tokio::time::sleep(HOUR).await;
        assert_eq!(lease.shared.confirmed(), Some(LAB), "{what}");
        tokio::time::sleep(HOUR / 6).await;
        assert_eq!(asked(&lab, from).len(), 3, "{what}: named, not asked again");
        drop(lease);
        lab.stop().await;
    }
}

/// Each answer to the question asked alone, as a watch starts: one that
/// refuses it marks the address, and no other does.
#[tokio::test(start_paused = true)]
async fn each_answer_to_the_question_alone() {
    for ((how, refuses), requests) in KINDS.into_iter().flat_map(|k| PLACED.map(|r| (k, r))) {
        let lab = start_at(WatchOptions::default(), requests).await;
        fails(&lab, Some(how));
        let from = Instant::now();
        let lease = lab.hub.watch(following(1)).unwrap();
        settle().await;
        assert!(waits_for_its_name(&lease));
        assert_eq!(lab.client.wildcard_refused(&lab.at), refuses, "{how:?}");
        tokio::time::sleep(HOUR / 5).await;
        let asked = asked(&lab, from);
        match refuses {
            true => as_wanted(&asked, &[Duration::ZERO], &format!("{how:?}")),
            // 10 s after the first, and twice as long after each.
            false => as_wanted(
                &asked,
                &[0, 10, 30, 70, 150, 310, 630].map(Duration::from_secs),
                &format!("{how:?}"),
            ),
        }
        drop(lease);
        lab.stop().await;
    }
}

/// The question goes by its own time however far apart the polls are: a
/// device busy as a point starts is asked again 10 s later, then 20 s after
/// that and so on, where it is polled each five minutes, or each hour, as
/// where it isn't polled at all. One it refused goes as that hour ends.
#[tokio::test(start_paused = true)]
async fn the_question_goes_by_its_own_time_between_polls_far_apart() {
    let far = PLACED.map(|r| (r, 300, true));
    let further = [false, true].map(|polled| (PLACED[0], 3600, polled));
    for (requests, every, polled) in far.into_iter().chain(further) {
        let every = Duration::from_secs(every);
        let what = format!("{requests:?}, polls {every:?}, polled {polled}");
        let options = WatchOptions {
            poll_every: every,
            ..polling()
        };
        let lab = start_at(options, requests).await;
        lab.unnamed(|unnamed| unnamed.alone = Some(Failure::BUSY));
        // A device without ReadPropertyMultiple, so no poll asks it.
        lab.quirks.refuse_rpm.store(true, Ordering::Relaxed);
        let polls = polled.then(|| lab.hub.watch(lab.object(ai(2))).unwrap());
        settle().await;
        let from = Instant::now();
        let lease = lab.hub.watch(following(1)).unwrap();
        tokio::time::sleep(HOUR / 5).await;
        let waits = [0, 10, 30, 70, 150, 310, 630].map(Duration::from_secs);
        within(&asked(&lab, from), &waits, LATE, &what);
        assert!(waits_for_its_name(&lease), "{what}");
        // From the next answer on it refuses the question for an hour.
        fails(&lab, Some(Failure::UNKNOWN_OBJECT));
        tokio::time::sleep(HOUR * 3 / 2).await;
        let asked = asked(&lab, from);
        let refused = asked[waits.len()];
        within(
            &asked[waits.len()..],
            &[refused, refused + HOUR],
            LATE,
            &what,
        );
        fails(&lab, None);
        tokio::time::sleep(HOUR).await;
        assert_eq!(lease.snapshot().state, Phase::Live, "{what}");
        drop((lease, polls));
        lab.stop().await;
    }
}

/// A question that would still be out as a poll is due goes after the poll,
/// so the points read there wait for nothing: polled each 12 s, a device
/// that has 3 s to answer isn't asked again after 10 s but after 12, and
/// then after 20 s, which leaves 4 before the next.
#[tokio::test(start_paused = true)]
async fn the_question_holds_up_no_poll() {
    let every = Duration::from_secs(12);
    let options = WatchOptions {
        poll_every: every,
        ..polling()
    };
    let lab = start(options, (3, 0)).await;
    lab.unnamed(|unnamed| unnamed.alone = Some(Failure::BUSY));
    lab.quirks.refuse_rpm.store(true, Ordering::Relaxed);
    let polls = lab.hub.watch(object(ai(2))).unwrap();
    settle().await;
    let from = Instant::now();
    let lease = lab.hub.watch(following(1)).unwrap();
    tokio::time::sleep(HOUR / 20).await;
    let waits = [0, 12, 32, 72, 152].map(Duration::from_secs);
    within(&asked(&lab, from), &waits, LATE, "polls 12s");
    assert!(waits_for_its_name(&lease));
    assert_eq!(polls.snapshot().state, Phase::Live);
    drop((lease, polls));
    lab.stop().await;
}

/// Each answer to the question in a poll, for its row alone where that can
/// fail so, and for the whole request: the points have their values from
/// that poll in any case, and the address is marked as by the question
/// alone.
#[tokio::test(start_paused = true)]
async fn each_answer_to_the_question_in_a_poll() {
    for ((how, refuses), requests) in KINDS.into_iter().flat_map(|k| PLACED.map(|r| (k, r))) {
        let row = match how {
            Failure::Error(class, code) => Some((class, code)),
            _ => None,
        };
        let ways = [Some((None, Some(how))), row.map(|row| (Some(row), None))];
        for (row, polls) in ways.into_iter().flatten() {
            let what = format!("{requests:?}, {how:?}, row {}", row.is_some());
            let lab = start_at(polling(), requests).await;
            let lease = lab.hub.watch(lab.object(ai(1))).unwrap();
            settle().await;
            lab.unnamed(|unnamed| (unnamed.row, unnamed.polls) = (row, polls));
            let from = Instant::now();
            tokio::time::sleep(EVERY + LATE).await;
            // A request that fails as a whole goes again without the time of
            // restart first, and has the question still.
            let more = usize::from(row.is_none());
            assert_eq!(lab.asked(from).1.len(), 1 + more, "{what}");
            assert_eq!(lab.client.wildcard_refused(&lab.at), refuses, "{what}");
            let snapshot = lease.snapshot();
            assert_eq!((snapshot.state, snapshot.polls), (Phase::Live, 1), "{what}");
            assert_eq!(present(&lease), Some(10.0), "{what}");
            // Refused, it is left at that; else it goes alone, is answered,
            // and rides again, as often as twice the wait allows.
            tokio::time::sleep(HOUR / 5).await;
            let (alone, polls) = lab.asked(from);
            match refuses {
                true => assert_eq!((alone.len(), polls.len()), (0, 1 + more), "{what}"),
                false => {
                    assert!((5..=6).contains(&alone.len()), "{what}: {alone:?}");
                    let polls = polls.len() - more;
                    assert!((5..=7).contains(&polls), "{what}: {polls}");
                }
            }
            drop(lease);
            lab.stop().await;
        }
    }
}

/// A device that fails its polls whether they ask its name or not: one
/// without ReadPropertyMultiple, which rejects the service, or one that
/// fails the whole request for a point it doesn't have. That says nothing
/// of the question, so the address isn't marked, and the question goes alone
/// after the first wait, by ReadProperty, which the device answers: the
/// polled point is confirmed, and a following one, started while the device
/// was being asked in vain, runs.
#[tokio::test(start_paused = true)]
async fn a_poll_that_fails_without_the_question_too_refuses_nothing() {
    let fails = REQUESTS.map(|r| (r, false));
    for (requests, lacks) in [(REQUESTS[0], true)].into_iter().chain(fails) {
        let what = format!("{requests:?}, lacks the service {lacks}");
        let lab = nameless(polling(), requests).await;
        // Its first read is answered, and the question after it isn't.
        lab.silent(|silent| silent.wildcard_alone = true);
        let lease = lab.hub.watch(object(ai(1))).unwrap();
        tokio::time::sleep(EVERY / 2).await;
        let quirks = &lab.quirks;
        let quirk = if lacks {
            &quirks.refuse_rpm
        } else {
            &quirks.fail_rpm
        };
        quirk.store(true, Ordering::Relaxed);
        let from = Instant::now();
        tokio::time::sleep(EVERY).await;
        assert!(!lab.client.wildcard_refused(&lab_at()), "{what}");
        lab.silent(|silent| silent.wildcard_alone = false);
        lab.client.low_level().add_device(LAB, &[2]).await.unwrap();
        let follows = lab.hub.watch(following(2)).unwrap();
        for hour in 1..=2 {
            tokio::time::sleep(HOUR).await;
            assert!(
                !lab.client.wildcard_refused(&lab_at()),
                "{what}, hour {hour}"
            );
            for lease in [&lease, &follows] {
                assert_eq!(lease.shared.confirmed(), Some(LAB), "{what}, hour {hour}");
                assert_eq!(lease.snapshot().state, Phase::Live, "{what}, hour {hour}");
            }
        }
        let (alone, polls) = lab.asked(from);
        // The device that fails the request for a point has the question
        // with one again each time it said its name, at waits that grow.
        let most = if lacks { 2 } else { 16 };
        assert!(
            alone.len() <= most && polls.len() <= most,
            "{what}: {alone:?} {polls:?}"
        );
        drop((lease, follows));
        lab.stop().await;
    }
}

/// A device that fails each poll that asks its name and leaves the question
/// unanswered alone, watched by a hub that takes one lost probe for silence:
/// that it answered in a poll doesn't make the question the probe, so the
/// device is never silent, and its point is live throughout.
#[tokio::test(start_paused = true)]
async fn an_answer_in_a_poll_makes_no_probe_of_the_question() {
    for requests in PLACED {
        let options = WatchOptions {
            silent_after: 1,
            ..polling()
        };
        let lab = start_at(options, requests).await;
        lab.unnamed(|unnamed| unnamed.polls = Some(Failure::BUSY));
        lab.silent(|silent| silent.wildcard_alone = true);
        let lease = lab.hub.watch(lab.object(ai(1))).unwrap();
        settle().await;
        for _ in 0..360 {
            tokio::time::sleep(EVERY).await;
            let snapshot = lease.snapshot();
            assert_eq!(snapshot.state, Phase::Live, "{requests:?}: {snapshot:?}");
        }
        assert!(!lab.lost(Instant::now() - HOUR).is_empty());
        drop(lease);
        lab.stop().await;
    }
}

/// A device that aborts each poll that asks its name, whether it says it
/// alone or not, polled for hours: the question costs it two requests or
/// three each time it goes, at waits twice as long each time, up to an
/// hour, and no poll beside that. The first of those polls asks for the time
/// of restart too, which leaves it first.
#[tokio::test(start_paused = true)]
async fn a_device_that_aborts_each_poll_with_the_question_costs_few_requests() {
    for (requests, alone) in REQUESTS.into_iter().flat_map(|r| [(r, false), (r, true)]) {
        let what = format!("{requests:?}, says it alone {alone}");
        let lab = nameless(polling(), requests).await;
        lab.unnamed(|unnamed| {
            unnamed.polls = Some(Failure::BUSY);
            unnamed.alone = (!alone).then_some(Failure::BUSY);
        });
        let leases: Vec<Lease> = (1..=3)
            .map(|n| lab.hub.watch(object(ai(n))).unwrap())
            .collect();
        tokio::time::sleep(Duration::from_secs(1)).await;
        for (hour, most) in [(1, 9), (2, 1)] {
            let from = Instant::now();
            tokio::time::sleep(HOUR).await;
            let (one, polls) = lab.asked(from);
            assert!(one.len() <= most, "{what}, hour {hour}: {one:?}");
            let first = usize::from(hour == 1);
            assert!(
                polls.len() <= most + first,
                "{what}, hour {hour}: {polls:?}"
            );
            assert!(!one.is_empty(), "{what}, hour {hour}");
            let timed = lab.timed(from).len();
            assert!(timed <= 1, "{what}, hour {hour}: {timed}");
            assert_eq!(lab.sent(READ_PROPERTY, from), one.len() + timed, "{what}");
            assert!(
                lab.sent(RPM, from) <= 361 + polls.len(),
                "{what}, hour {hour}"
            );
        }
        for lease in &leases {
            assert_eq!(lease.snapshot().state, Phase::Live);
            assert_eq!(lease.shared.confirmed(), alone.then_some(LAB));
        }
        drop(leases);
        lab.stop().await;
    }
}

/// A following point that starts while the question waits isn't started
/// unconfirmed, and sends no question of its own: it waits for the same
/// answer as the first.
#[tokio::test(start_paused = true)]
async fn a_following_point_waits_with_the_one_before_it() {
    let lab = start(WatchOptions::default(), REQUESTS[1]).await;
    fails(&lab, Some(Failure::BUSY));
    let from = Instant::now();
    let first = lab.hub.watch(following(1)).unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    let second = lab.hub.watch(following(2)).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(waits_for_its_name(&second), "{:?}", second.snapshot());
    assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0);
    assert_eq!(asked(&lab, from).len(), 1);
    fails(&lab, None);
    tokio::time::sleep(EVERY).await;
    for lease in [&first, &second] {
        assert_eq!(lease.snapshot().state, Phase::Live);
        assert_eq!(lease.shared.confirmed(), Some(LAB));
    }
    assert_eq!(asked(&lab, from).len(), 2);
    drop((first, second));
    lab.stop().await;
}

/// The device says it is another at the later question: the following point
/// is given up for that one, with nothing of its taken.
#[tokio::test(start_paused = true)]
async fn a_device_that_says_it_is_another_later_gives_the_point_up() {
    let lab = start(WatchOptions::default(), REQUESTS[1]).await;
    fails(&lab, Some(Failure::BUSY));
    let from = Instant::now();
    let lease = lab.hub.watch(following(1)).unwrap();
    settle().await;
    assert!(waits_for_its_name(&lease));
    fails(&lab, None);
    *lab.quirks.named.lock().unwrap() = Some(LAB + 1);
    tokio::time::sleep(EVERY + LATE).await;
    let snapshot = lease.snapshot();
    let (watched, found) = (LAB, LAB + 1);
    assert_eq!(
        snapshot.why,
        Some(Why::Replaced {
            watched,
            found: Some(found)
        })
    );
    assert_eq!(snapshot.state, Phase::Unreachable);
    assert!(present(&lease).is_none());
    assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0);
    drop(lease);
    lab.stop().await;
}

/// The device falls silent while the point waits, and comes back later: it
/// is asked again, and the point starts.
#[tokio::test(start_paused = true)]
async fn a_point_waits_for_its_name_through_a_silence() {
    for requests in PLACED {
        let lab = start_at(WatchOptions::default(), requests).await;
        fails(&lab, Some(Failure::BUSY));
        let lease = lab.hub.watch(following(1)).unwrap();
        settle().await;
        assert!(waits_for_its_name(&lease));
        fails(&lab, None);
        lab.quirks.muted.store(true, Ordering::Relaxed);
        let from = Instant::now();
        tokio::time::sleep(HOUR / 6).await;
        let sent = lab.services().len();
        assert!(sent <= 30, "{sent} requests to a silent device");
        assert!(!lab.lost(from).is_empty() || sent > 2, "it is probed");
        assert_ne!(lease.snapshot().state, Phase::Live);
        lab.quirks.muted.store(false, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(75)).await;
        let snapshot = lease.snapshot();
        assert_eq!(snapshot.state, Phase::Live, "{requests:?}: {snapshot:?}");
        assert_eq!(lease.shared.confirmed(), Some(LAB));
        drop(lease);
        lab.stop().await;
    }
}

/// A following point dropped while it waits for the name: the scheduler
/// ends with it, and the device is asked nothing more.
#[tokio::test(start_paused = true)]
async fn a_point_dropped_while_it_waits_asks_nothing_more() {
    let lab = start(WatchOptions::default(), REQUESTS[0]).await;
    fails(&lab, Some(Failure::BUSY));
    let lease = lab.hub.watch(following(1)).unwrap();
    settle().await;
    assert!(waits_for_its_name(&lease));
    drop(lease);
    let sent = lab.services().len();
    tokio::time::sleep(HOUR).await;
    assert_eq!(lab.services().len(), sent);
    lab.stop().await;
}

/// The one decision, for each error a question may end with: what refuses
/// it, what may pass, and what isn't the device's answer at all.
#[test]
fn what_refuses_the_question() {
    use bacnet_types::enums::ConfirmedServiceChoice;
    use bacnet_types::error::{Error, RemoteError, SegmentationError};
    for (how, refuses) in KINDS {
        let error = Error::Remote(match how {
            Failure::Error(class, code) => RemoteError::Error { class, code },
            Failure::Reject(reason) => RemoteError::Reject { reason },
            Failure::Abort(reason) => RemoteError::Abort { reason },
        });
        assert_eq!(refuses_wildcard(&error), refuses, "{how:?}");
    }
    let service = ConfirmedServiceChoice::READ_PROPERTY;
    let unread = [
        Error::decoding(0, "names no device"),
        Error::buffer_too_short(4, 2),
        Error::UnexpectedAck {
            service,
            complex: false,
        },
    ];
    for error in unread {
        assert!(refuses_wildcard(&error), "{error}");
        assert_eq!(NameAnswer::from(&Err(error)), NameAnswer::Refused);
    }
    // The request itself failed, on this side or on the way: no answer to
    // the question, whatever else it is.
    let failed = [
        Error::Segmentation(SegmentationError::NegativeAckRetriesExhausted),
        Error::Segmentation(SegmentationError::PeerSegmentLimit {
            segments: 3,
            max: 2,
        }),
        Error::SendTooLong {
            length: 60,
            limit: 50,
        },
        Error::RoutedPathTooLong { dnet: 7 },
        Error::RequestCutOff { sent: true },
        Error::ReceiveEnded { sent: true },
    ];
    for error in failed {
        assert!(!refuses_wildcard(&error), "{error}");
        assert_ne!(NameAnswer::from(&Err(error)), NameAnswer::Refused);
    }
    let timeout = Error::Timeout(Duration::from_secs(6));
    assert!(!refuses_wildcard(&timeout));
    assert_eq!(NameAnswer::from(&Err(timeout)), NameAnswer::Silent);
    // No route to the device: the client sent nothing.
    let unsent = Error::UnknownDevice {
        device: lab_at().to_string(),
    };
    assert!(!refuses_wildcard(&unsent));
    assert_eq!(NameAnswer::from(&Err(unsent)), NameAnswer::Unasked);
}

/// An address nothing was known of when it was marked: the first device to
/// announce itself there may be another than the one that refused, so the
/// mark goes. Marked again, it stays while that device announces itself, and
/// goes with the next.
#[tokio::test(start_paused = true)]
async fn the_first_announcement_at_a_marked_address_ends_the_mark() {
    let lab = nameless(polling(), REQUESTS[0]).await;
    let marked = || lab.client.wildcard_refused(&lab_at());
    lab.client.refuse_wildcard(&lab_at());
    assert!(marked());
    for (announced, stays) in [(1, false), (1, true), (2, false)] {
        lab.client.refuse_wildcard(&lab_at());
        lab.announce(LAB + announced);
        settle().await;
        assert_eq!(marked(), stays, "device {announced} more");
    }
    lab.stop().await;
}

/// Another part of the client marks the address while the question waits
/// here: it goes once that hour is over, not before.
#[tokio::test(start_paused = true)]
async fn a_question_that_waits_heeds_a_mark_made_meanwhile() {
    let lab = start(WatchOptions::default(), REQUESTS[1]).await;
    fails(&lab, Some(Failure::BUSY));
    let from = Instant::now();
    let lease = lab.hub.watch(following(1)).unwrap();
    tokio::time::sleep(EVERY / 2).await;
    lab.client.refuse_wildcard(&lab_at());
    fails(&lab, None);
    // The device is heard from, so the table keeps its row and the client
    // the mark.
    for _ in 0..6 {
        tokio::time::sleep(HOUR / 6).await;
        assert!(waits_for_its_name(&lease));
        lab.client.low_level().add_device(LAB, &[2]).await.unwrap();
    }
    assert_eq!(asked(&lab, from).len(), 1);
    tokio::time::sleep(EVERY).await;
    assert_eq!(asked(&lab, from).len(), 2);
    assert_eq!(lease.snapshot().state, Phase::Live);
    drop(lease);
    lab.stop().await;
}

/// Announcements of ever other devices at the address make the client
/// forget its mark each time, as the hour of a refused question ends: the
/// question a point waits for goes once all the same.
#[tokio::test(start_paused = true)]
async fn a_flood_of_announcements_draws_one_question_an_hour() {
    let lab = start(WatchOptions::default(), REQUESTS[0]).await;
    fails(&lab, Some(Failure::UNKNOWN_OBJECT));
    let from = Instant::now();
    let lease = lab.hub.watch(following(1)).unwrap();
    tokio::time::sleep(HOUR - EVERY).await;
    for other in 0..1_000 {
        lab.announce(LAB + 100 + other);
        tokio::time::sleep(EVERY / 200).await;
    }
    assert!(!lab.client.wildcard_refused(&lab_at()), "forgotten");
    assert!(waits_for_its_name(&lease));
    let hours = [Duration::ZERO, HOUR];
    as_wanted(&asked(&lab, from), &hours, "in the flood");
    drop(lease);
    lab.stop().await;
}
