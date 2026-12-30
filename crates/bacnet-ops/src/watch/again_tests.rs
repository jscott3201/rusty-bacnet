//! Points read again on request (#3232): each has one update and keeps its
//! subscription, however many calls there are; the reads keep to the device's
//! gate and the client's rate, and the polls and checks run on from them.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_services::rpm::ReadAccessResult;
use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::check_tests::{increment, is_check, silently};
use super::follow_tests::move_to_three;
use super::hub::{Backoff, Lifetime, Reads, WatchOptions};
use super::move_cue_tests::{Handle, Lab as Bus};
use super::stream_tests::{latest, number, ready, until};
use super::test_cases::by_case;
use super::test_lab::altered::Alter;
use super::test_lab::{LAB, Lab, RP, RPM, SUBSCRIBE_COV, ai, lab_at, nc, object, settle};
use super::test_site::{self, NEAR, Site};
use super::{State, Update, Via, Watch, WatchControl, WatchError, Why};
use crate::device::test_bus::{N, at, server, stop};
use crate::limits::RequestLimits;

mod bounds;

/// How late the scheduler may look at what is due.
const TICK: Duration = Duration::from_millis(250);

/// The poll interval of the hubs here.
const POLL: Duration = Duration::from_secs(10);

const MINUTE: Duration = Duration::from_secs(60);

/// A hub as [`WatchSettings`](super::WatchSettings) makes it by default: it
/// only subscribes, and asks for nothing the checks need. No renewal comes
/// while a test goes on.
fn only_subscribes() -> WatchOptions {
    WatchOptions {
        lifetime: Lifetime::MAX,
        reads: Reads::value(),
        poll_every: POLL,
        ..WatchOptions::default()
    }
}

/// A watch of `objects` on the lab device, once all are started and told.
async fn watching(
    lab: &Lab,
    objects: &[bacnet_types::primitives::ObjectIdentifier],
) -> (Watch, WatchControl) {
    let mut watch = lab
        .hub
        .stream(objects.iter().map(|of| object(*of)))
        .unwrap();
    let control = watch.control();
    // The notifications the subscriptions begin with too.
    tokio::time::sleep(Duration::from_secs(3)).await;
    latest(&mut watch).await;
    (watch, control)
}

/// All updates that wait once the lab has settled.
async fn updates(watch: &mut Watch) -> Vec<Update> {
    settle().await;
    std::iter::from_fn(|| ready(watch)).collect()
}

/// The one update that waits once the lab has settled.
async fn only(watch: &mut Watch) -> Update {
    let mut all = updates(watch).await;
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

/// A subscribed point whose value didn't change has one update for a call,
/// with a new time, and no new subscription.
async fn one_update(options: WatchOptions) {
    let lab = Lab::start(options).await;
    let (mut watch, control) = watching(&lab, &[ai(1), ai(2)]).await;
    let from = Instant::now();
    assert_eq!(control.read_again(), Ok(2));
    let both = updates(&mut watch).await;
    assert_eq!(both.len(), 2, "one for each: {both:?}");
    for update in &both {
        assert_eq!(
            (update.via, &update.state),
            (Some(Via::Check), &State::Subscribed)
        );
        assert_eq!((update.check_failures, number(update)), (0, Some(10.0)));
    }
    assert_eq!(
        lab.sent_at(RPM).last(),
        Some(&from),
        "at once, in one request"
    );
    tokio::time::sleep(POLL).await;
    let after = updates(&mut watch).await;
    assert!(after.is_empty(), "{after:?}");
    assert_eq!((lab.sent(RPM, from), lab.sent(SUBSCRIBE_COV, from)), (1, 0));
    drop((watch, control));
    lab.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_subscribed_point_read_again_has_one_update_and_no_new_subscription() {
    one_update(WatchOptions {
        check_every: Some(5 * MINUTE),
        ..WatchOptions::default()
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_hub_that_only_subscribes_reads_at_once() {
    one_update(only_subscribes()).await;
}

/// Forty devices, five requests a second: the reads take eight seconds.
#[tokio::test(start_paused = true)]
async fn the_reads_of_many_devices_keep_to_the_rate() {
    let devices: Vec<u8> = (NEAR..NEAR + 40).collect();
    let requests = RequestSettings::new();
    let site = Site::start_with(&devices, only_subscribes(), requests, RequestLimits::new(5));
    let site = site.await;
    let points = devices.iter().map(|n| test_site::point(*n, 1));
    let mut watch = site.hub.stream(points).unwrap();
    let control = watch.control();
    tokio::time::sleep(MINUTE).await;
    updates(&mut watch).await;
    let from = Instant::now();
    assert_eq!(control.read_again(), Ok(40));
    tokio::time::sleep(POLL).await;
    let sent: Vec<Instant> = site.sent(from).iter().map(|sent| sent.at).collect();
    assert_eq!(sent.len(), 40, "{:?}", site.sent(from));
    for two in sent.windows(2) {
        let apart = two[1] - two[0];
        assert!(apart >= Duration::from_millis(199), "{apart:?}");
    }
    assert_eq!(updates(&mut watch).await.len(), 40);
    drop((watch, control));
    site.stop().await;
}

/// A hundred calls while the read waits at the device's gate are that one
/// read, and a hundred while one is out are one more.
#[tokio::test(start_paused = true)]
async fn a_hundred_calls_make_two_reads_at_most() {
    let lab = Lab::start(only_subscribes()).await;
    let (mut watch, control) = watching(&lab, &[ai(1), nc(1)]).await;
    *lab.quirks.rpm_takes.lock().unwrap() = Duration::from_millis(500);
    let from = Instant::now();
    let held = lab.client.limits().turn(&lab_at()).await.unwrap();
    for _ in 0..100 {
        control.read_again().unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(lab.sent(RPM, from), 0, "it waits for the gate");
    drop(held);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(lab.sent(RPM, from), 1);
    let from = Instant::now();
    for _ in 0..100 {
        control.read_again().unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(lab.sent(RPM, from), 2);
    let all = updates(&mut watch).await;
    assert!(all.iter().any(is_check), "{all:?}");
    drop((watch, control));
    lab.stop().await;
}

/// A check read of the first point.
fn is_ai1_checked(update: &Update) -> bool {
    is_check(update) && update.point == object(ai(1))
}

/// The device's polls go on an interval after the read, and the point's check
/// a check interval after it.
#[tokio::test(start_paused = true)]
async fn polls_and_checks_run_on_from_the_read() {
    let options = WatchOptions {
        check_every: Some(MINUTE),
        poll_every: POLL,
        ..WatchOptions::default()
    };
    let lab = Lab::start(options).await;
    let (mut watch, control) = watching(&lab, &[ai(1), nc(1)]).await;
    let last = *lab.sent_at(RPM).last().unwrap();
    // Between two polls, and long after the subscription was made.
    tokio::time::sleep_until(last + 3 * POLL + Duration::from_secs(4)).await;
    updates(&mut watch).await;
    let from = Instant::now();
    control.read_again_of([&object(ai(1))]).unwrap();
    until(&mut watch, is_ai1_checked).await;
    assert_eq!(Instant::now(), from);
    until(&mut watch, is_ai1_checked).await;
    let after = from.elapsed();
    assert!(after >= MINUTE && after <= MINUTE + TICK, "{after:?}");
    let polls = lab.sent_at(RPM).into_iter().filter(|at| *at >= from);
    let polls: Vec<Instant> = polls.collect();
    assert_eq!(polls.len(), 7, "{polls:?}");
    for (number, poll) in (0u32..).zip(&polls) {
        let off = (*poll - from).abs_diff(POLL * number);
        assert!(off <= TICK, "poll {number} is off by {off:?}");
    }
    drop((watch, control));
    lab.stop().await;
}

/// The read unanswered, the device being there: counted, one update, and the
/// point as it was.
#[tokio::test(start_paused = true)]
async fn a_failed_read_again_is_counted_as_a_check_is() {
    let lab = Lab::start(only_subscribes()).await;
    let (mut watch, control) = watching(&lab, &[ai(1), ai(2)]).await;
    lab.silent(|silent| silent.property = Some((ai(1), PropertyIdentifier::PRESENT_VALUE)));
    control.read_again_of([&object(ai(1))]).unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let failed = only(&mut watch).await;
    assert_eq!((failed.check_failures, is_check(&failed)), (1, false));
    assert_eq!(
        (&failed.state, number(&failed)),
        (&State::Subscribed, Some(10.0))
    );
    drop((watch, control));
    lab.stop().await;
}

/// A change the subscription didn't report: delivered, read again a poll
/// interval later though the hub makes no checks, and found silent then.
#[tokio::test(start_paused = true)]
async fn a_value_that_disagrees_is_confirmed_a_poll_later_without_checks() {
    let lab = Lab::start(only_subscribes()).await;
    increment(&lab, 1.0).await;
    let (mut watch, control) = watching(&lab, &[ai(1)]).await;
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    let from = Instant::now();
    control.read_again().unwrap();
    let read = only(&mut watch).await;
    assert_eq!(
        (&read.state, number(&read)),
        (&State::Subscribed, Some(36.0))
    );
    let silent = until(&mut watch, |u| u.silences == 1).await;
    assert_eq!(silent.state, State::Polled { why: Why::Silent });
    let after = from.elapsed();
    assert!(after >= POLL && after <= POLL + 2 * TICK, "{after:?}");
    drop((watch, control));
    lab.stop().await;
}

/// Calls soon after one another, the notification of the change they read
/// still under way: no silence. The poll an interval after the last of them
/// tells whether it came.
#[tokio::test(start_paused = true)]
async fn two_reads_in_a_row_find_no_silence() {
    for comes in [true, false] {
        let lab = Lab::start(only_subscribes()).await;
        increment(&lab, 1.0).await;
        let (mut watch, control) = watching(&lab, &[ai(1)]).await;
        silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
        for _ in 0..4 {
            control.read_again().unwrap();
            let read = only(&mut watch).await;
            assert_eq!((is_check(&read), read.silences), (true, 0));
            assert_eq!(read.state, State::Subscribed);
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        if comes {
            let lease = lab.hub.watch(object(ai(1))).unwrap();
            lab.notify(lease.shared.process, LAB, ai(1), 36.0);
        }
        tokio::time::sleep(POLL).await;
        let last = latest(&mut watch).await.unwrap();
        assert_eq!(last.silences, u64::from(!comes), "{last:?}");
        drop((watch, control));
        lab.stop().await;
    }
}

/// How the object's COV_Increment can't be had, or can.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Increment {
    Given,
    Unanswered,
    /// The device takes no ReadPropertyMultiple, so nothing asks for it.
    ByReadProperty,
}

const INCREMENTS: [Increment; 3] = [
    Increment::Given,
    Increment::Unanswered,
    Increment::ByReadProperty,
];

/// The hub makes no checks, so nothing asked for the increment before. A
/// change within it is no silence, nor is any while it can't be had; and that
/// it was asked for shows in no row.
async fn is_no_silence(has: Increment) {
    let lab = Lab::start(only_subscribes()).await;
    let property = PropertyIdentifier::COV_INCREMENT;
    increment(&lab, 1.0).await;
    match has {
        Increment::Given => {}
        Increment::Unanswered => lab.silent(|silent| silent.every = Some(property)),
        Increment::ByReadProperty => lab.quirks.refuse_rpm.store(true, Ordering::Relaxed),
    }
    let (mut watch, control) = watching(&lab, &[ai(1)]).await;
    let value = if has == Increment::Given { 10.5 } else { 36.0 };
    silently(&lab, ai(1), PropertyValue::Real(value)).await;
    for calls in 1..=2 {
        let from = Instant::now();
        control.read_again().unwrap();
        tokio::time::sleep(2 * POLL).await;
        let read = only(&mut watch).await;
        assert_eq!((is_check(&read), read.check_failures), (true, 0), "{has:?}");
        assert_eq!(
            (&read.state, number(&read)),
            (&State::Subscribed, Some(value.into()))
        );
        assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0);
        // Known to go unanswered, it isn't asked for again.
        let lost = usize::from(has == Increment::Unanswered && calls == 1);
        assert_eq!(lab.lost(from).len().min(1), lost, "{has:?}");
    }
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    let rows = lease.snapshot().rows;
    assert!(rows.iter().all(|(of, _)| *of != property), "{rows:?}");
    drop((watch, control, lease));
    lab.stop().await;
}

by_case!(is_no_silence in INCREMENTS: given, unanswered, by_read_property);

/// A hub that checks each minute a point of a device that gives no increment,
/// and a watch of it.
async fn unmeasured() -> (Lab, Watch, WatchControl) {
    let options = WatchOptions {
        check_every: Some(MINUTE),
        ..only_subscribes()
    };
    let lab = Lab::start(options).await;
    let property = PropertyIdentifier::COV_INCREMENT;
    lab.silent(|silent| silent.every = Some(property));
    let mut watch = lab.hub.stream([object(ai(1))]).unwrap();
    let control = watch.control();
    until(&mut watch, |u| u.state == State::Subscribed).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    latest(&mut watch).await;
    let lease = lab.hub.watch(object(ai(1))).unwrap();
    assert!(lease.shared.lock().reference.is_unmeasured());
    drop(lease);
    (lab, watch, control)
}

/// The device's answer has an error for each value.
fn refuse_values(results: &mut [ReadAccessResult]) {
    refuse(results, PropertyIdentifier::PRESENT_VALUE);
}

/// `results` with an error for each `property`.
fn refuse(results: &mut [ReadAccessResult], property: PropertyIdentifier) {
    let all = results.iter_mut().flat_map(|of| &mut of.list_of_results);
    for one in all.filter(|one| one.property_identifier == property) {
        one.property_value = None;
        one.error = Some((ErrorClass::PROPERTY, ErrorCode::OTHER));
    }
}

/// Calls so many seconds apart, how manieth of them has no value, and by which
/// of its attempts the hub finds the silence.
///
/// An attempt is a check, a minute after the last, and the read that confirms
/// it a poll interval later. Each rides in the first read that goes then, and
/// is in vain if that is one of those without a value. The next check is 9
/// reads on where they are 7 s apart, and 55 where 1 s: none of those again,
/// nor is the read 2 or 10 after it. With 50 s between them the hub's own go
/// between the calls.
const CALLS: [(u32, u32, u32); 5] = [(1, 0, 1), (7, 0, 1), (7, 4, 2), (1, 30, 2), (50, 1, 1)];

/// Calls more often than the checks don't hide a silent subscription where
/// they can't judge it, whether they are answered or not: the hub's own checks
/// go when they were to.
async fn calls_hide_no_silence((every, fails, attempts): (u32, u32, u32)) {
    let (lab, mut watch, control) = unmeasured().await;
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    let every = Duration::from_secs(every.into());
    // The first read after an instant comes no later: the next call's, with
    // what the lab needs to settle, or the next poll.
    let gap = (every + 2 * TICK).min(POLL + TICK);
    let bound = attempts * (MINUTE + POLL + 2 * gap);
    let from = Instant::now();
    let (mut silences, mut failures) = (0, 0);
    for call in 1.. {
        let fail = fails > 0 && call % fails == 0;
        let refuse: Option<Alter> = fail.then_some(|all| refuse_values(all));
        *lab.quirks.alter_rpm.lock().unwrap() = refuse;
        control.read_again().unwrap();
        settle().await;
        *lab.quirks.alter_rpm.lock().unwrap() = None;
        tokio::time::sleep(every).await;
        for update in updates(&mut watch).await {
            silences = update.silences;
            failures = failures.max(update.check_failures);
        }
        if silences > 0 {
            break;
        }
        assert!(from.elapsed() <= bound, "not after {bound:?}");
    }
    assert_eq!(silences, 1);
    assert_eq!(failures > 0, fails > 0, "each failure is counted");
    drop((watch, control));
    lab.stop().await;
}

by_case!(
    calls_hide_no_silence in CALLS:
    each_second, each_7_s, a_fourth_fails, a_thirtieth_fails, all_fail
);

/// A check read disagreed. The read for a call has the value reported before,
/// and clears nothing: the hub's own next read confirms the silence.
#[tokio::test(start_paused = true)]
async fn a_call_clears_no_suspicion_while_the_increment_is_unknown() {
    let (lab, mut watch, control) = unmeasured().await;
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    until(&mut watch, is_check).await;
    silently(&lab, ai(1), PropertyValue::Real(10.0)).await;
    control.read_again().unwrap();
    settle().await;
    let read = only(&mut watch).await;
    assert_eq!((number(&read), read.silences), (Some(10.0), 0));
    silently(&lab, ai(1), PropertyValue::Real(36.0)).await;
    tokio::time::sleep(POLL + 2 * TICK).await;
    let confirmed = latest(&mut watch).await.unwrap();
    assert_eq!(confirmed.silences, 1, "{confirmed:?}");
    drop((watch, control));
    lab.stop().await;
}

/// A call every second to a device that is silent: a probe at once, and one
/// every ten seconds then. Each point is read as the device answers again.
#[tokio::test(start_paused = true)]
async fn a_silent_device_is_probed_at_once_and_every_ten_seconds_at_most() {
    let options = WatchOptions {
        poll_backoff: Backoff::fixed(20 * MINUTE),
        ..only_subscribes()
    };
    let lab = Lab::start(options).await;
    let (mut watch, control) = watching(&lab, &[ai(1), nc(1)]).await;
    lab.off_the_link(true);
    until(&mut watch, |u| !is_reached(u)).await;
    tokio::time::sleep(2 * MINUTE).await;
    updates(&mut watch).await;
    let from = Instant::now();
    let point = [object(ai(1)), object(nc(1))];
    for second in 0..35 {
        control.read_again_of([&point[second % 2]]).unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let mut probes = lab.sent_at(RP);
    probes.retain(|at| *at >= from);
    let after: Vec<Duration> = probes.iter().map(|at| *at - from).collect();
    assert_eq!(after.len(), 4, "{after:?}");
    for (number, after) in (0u32..).zip(&after) {
        let off = after.abs_diff(Duration::from_secs(10) * number);
        assert!(off <= TICK * number, "{after:?}");
    }
    assert_eq!(lab.sent(RPM, from), 0, "no more than that");
    lab.off_the_link(false);
    // The last call waits for the ten seconds to be over.
    let back = until(&mut watch, |u| u.point == point[0] && is_reached(u)).await;
    assert_eq!(back.state, State::Subscribed);
    let within = from + Duration::from_secs(41);
    assert!(Instant::now() <= within, "{:?}", from.elapsed());
    assert_eq!(lab.sent(SUBSCRIBE_COV, from), 0);
    drop((watch, control));
    lab.stop().await;
}

fn is_reached(update: &Update) -> bool {
    !matches!(update.state, State::Unreachable { .. })
}

/// A subscribed point that alone goes unanswered is asked after the next poll
/// for a call, where the hub makes no checks too, and not at once: for no
/// more than that, once.
#[tokio::test(start_paused = true)]
async fn a_point_silent_alone_is_asked_in_its_next_gap() {
    let options = WatchOptions {
        poll_backoff: Backoff::fixed(20 * MINUTE),
        ..only_subscribes()
    };
    let lab = Lab::start(options).await;
    let (mut watch, control) = watching(&lab, &[ai(1), nc(1)]).await;
    lab.silent(|silent| silent.objects = vec![ai(1)]);
    control.read_again().unwrap();
    until(&mut watch, |u| u.check_failures == 1).await;
    tokio::time::sleep(2 * MINUTE).await;
    let alone = |from| lab.sent(RP, from);
    let last = *lab.sent_at(RPM).last().unwrap();
    tokio::time::sleep_until(last + POLL + Duration::from_secs(3)).await;
    updates(&mut watch).await;
    // One that fails too, and then one that is answered.
    for answers in [false, true] {
        if answers {
            lab.silent(|silent| silent.objects.clear());
        }
        let from = Instant::now();
        control.read_again_of([&object(ai(1))]).unwrap();
        settle().await;
        assert_eq!(alone(from) + lab.sent(RPM, from), 0, "not at once");
        tokio::time::sleep(POLL).await;
        assert_eq!(alone(from), 1);
        tokio::time::sleep(4 * POLL).await;
        assert_eq!(alone(from), 1, "once");
        let all = updates(&mut watch).await;
        let mut of = all.iter().filter(|update| update.point == object(ai(1)));
        let update = of.next().unwrap();
        assert!(of.next().is_none(), "{all:?}");
        assert_eq!((is_check(update), update.check_failures), (answers, 2));
        assert_eq!(update.state, State::Subscribed);
    }
    drop((watch, control));
    lab.stop().await;
}

/// Points the device answers one by one and never together, on a hub that
/// makes no checks: after the second call it is known, and the next cost no
/// timeout.
#[tokio::test(start_paused = true)]
async fn points_never_answered_together_are_split_once_without_checks() {
    let lab = Lab::start(only_subscribes()).await;
    let (mut watch, control) = watching(&lab, &[ai(1), ai(2)]).await;
    lab.silent(|silent| silent.together = vec![(vec![ai(1), ai(2)], 1)]);
    for calls in 1..=5u64 {
        let from = Instant::now();
        control.read_again().unwrap();
        tokio::time::sleep(5 * MINUTE).await;
        let all = updates(&mut watch).await;
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all.iter().all(is_check), "{all:?}");
        let lost = lab.lost(from).len();
        assert_eq!(lost, usize::from(calls <= 2), "call {calls}");
    }
    drop((watch, control));
    lab.stop().await;
}

/// Only the points named are read, each once, and one the watch doesn't hold
/// isn't; a watch that ended takes no call.
#[tokio::test(start_paused = true)]
async fn only_the_points_named_are_asked() {
    let lab = Lab::start(only_subscribes()).await;
    let (mut watch, control) = watching(&lab, &[ai(1), ai(2)]).await;
    let [one, two, other] = [1, 2, 3].map(|input| object(ai(input)));
    assert_eq!(control.read_again_of([&one, &other, &one]), Ok(1));
    assert_eq!(only(&mut watch).await.point, one);
    assert_eq!(control.read_again_of([&other]), Ok(0));
    assert_eq!(control.remove([&one]), Ok(1));
    settle().await;
    let from = Instant::now();
    assert_eq!(control.read_again(), Ok(1));
    assert_eq!(only(&mut watch).await.point, two);
    assert_eq!(lab.sent(RPM, from) + lab.sent(RP, from), 1);
    drop(watch);
    assert_eq!(control.read_again(), Err(WatchError::Closed));
    assert_eq!(control.read_again_of([&two]), Err(WatchError::Closed));
    lab.stop().await;
}

/// Another device took the address: the point is given up, and a call sends
/// nothing for it.
#[tokio::test(start_paused = true)]
async fn a_point_given_up_stays_so() {
    let mut lab = Bus::new(Handle::Pinned).await;
    stop(vec![lab.servers.remove(0)]).await;
    lab.servers
        .push(server(lab.bus.port(2), N + 1, "taker").await);
    lab.bus.i_am(2, N + 1);
    until(&mut lab.watch, |u| matches!(u.state, State::Gone { .. })).await;
    settle().await;
    let sent = lab.sent.lock().len();
    assert_eq!(lab.watch.control().read_again(), Ok(1));
    tokio::time::sleep(5 * MINUTE).await;
    assert!(ready(&mut lab.watch).is_none());
    assert_eq!(lab.sent.lock().len(), sent);
    lab.bus.i_am(2, N);
    lab.stop().await;
}

/// A following point whose device moved is read where that is now.
#[tokio::test(start_paused = true)]
async fn a_point_handed_to_another_address_is_read_there() {
    let mut lab = Bus::new(Handle::Follows).await;
    move_to_three(&mut lab).await;
    until(&mut lab.watch, |u| u.state == State::Subscribed).await;
    updates(&mut lab.watch).await;
    assert_eq!(lab.watch.control().read_again(), Ok(1));
    let read = only(&mut lab.watch).await;
    assert_eq!((read.via, read.at), (Some(Via::Check), at(3)));
    lab.bus.unsilence(2);
    lab.stop().await;
}
