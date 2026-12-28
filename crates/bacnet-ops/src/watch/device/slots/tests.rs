//! The slot rules on a scheduler built bare beside the lab's hub (#3138): a
//! start keeps its slot until it ends, a subscription that may linger until
//! a cancel of it is answered or it lapses, a start that may take a slot
//! goes after the cancels queued, and while the device is silent its
//! cancels wait without holding other requests up, nor for more than one
//! unanswered probe after its wait.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use bacnet_client::client::{ManagedCovSubscriptionOptions, Station};
use bacnet_transport::test_transport::TestTransport;
use bytes::Bytes;
use tokio::time::Instant;

use super::super::super::hub::WatchOptions;
use super::super::super::jobs::{CancelEnd, Skipped};
use super::super::super::name_refusal_tests::following;
use super::super::super::shared::{DeviceSlot, Running, Shared};
use super::super::super::test_lab::{LAB, Lab, ai, lab_at, object};
use super::super::super::{PointOptions, Why};
use super::super::moves::give_up;
use super::super::{Device, Done, Holder, Mode, Op, Row};
use super::Lingering;
use crate::client::batch::isolate::{ProbeEnd, Probed};

/// A lab whose hub subscribes at most `max` points of a device, or any
/// number with `None`.
async fn lab(max: Option<usize>) -> Lab {
    let options = WatchOptions {
        max_subscriptions: max,
        ..WatchOptions::default()
    };
    Lab::start(options).await
}

/// A scheduler at the lab device's address with no points.
fn bare(lab: &Lab) -> Device<TestTransport> {
    Device {
        inner: Arc::clone(&lab.hub.inner),
        address: lab_at(),
        slot: Arc::new(DeviceSlot::new()),
        locating: BTreeSet::new(),
        ids: Default::default(),
        moves: Default::default(),
        rows: BTreeMap::new(),
        ops: VecDeque::new(),
        line: Default::default(),
        schedule: Default::default(),
        checking: None,
        lingering: Lingering::new(Duration::from_secs(300), BTreeMap::new()),
    }
}

/// The entry of AI `process`, the hub's `order`th point.
fn entry(process: u32, order: u64) -> Arc<Shared> {
    let point = (object(ai(process)), PointOptions::default());
    Arc::new(Shared::new(point, (process, order), 4, lab_at()))
}

/// Add AI `process`'s point, the hub's `order`th, to `device` in `mode`.
fn add(device: &mut Device<TestTransport>, process: u32, order: u64, mode: Mode) -> &mut Row {
    let row = Row {
        shared: entry(process, order),
        running: Running::new(&device.inner.registry),
        mode,
        target: Some(Station::local(&[2])),
        removing: false,
        moved: None,
        unsaid: false,
        resubscribe: None,
        capped: false,
        checked: None,
        suspected: None,
        silenced: None,
        alone: Default::default(),
    };
    device.rows.insert(process, row);
    device.rows.get_mut(&process).unwrap()
}

/// Queue the cancel of AI `process`'s subscription, a point that stays.
fn cancel(device: &mut Device<TestTransport>, process: u32) {
    let shared = entry(process, 0);
    let running = Running::new(&device.inner.registry);
    let target = Station::local(&[2]);
    device.queue_cancel(&shared, Holder::Alone(running), target, None);
}

/// A start keeps its slot until it ends, its point removed meanwhile.
#[tokio::test(start_paused = true)]
async fn a_start_keeps_its_slot() {
    let lab = lab(Some(1)).await;
    let mut device = bare(&lab);
    add(&mut device, 1, 0, Mode::Starting).removing = true;
    add(&mut device, 2, 1, Mode::Polled).capped = true;
    assert!(!device.may_subscribe(2), "the start may still subscribe");
    device.rows.remove(&1);
    assert!(device.may_subscribe(2));
    drop(device);
    lab.stop().await;
}

/// A subscription that may linger holds a slot whatever the ranks: until a
/// cancel of it is answered, or until a lifetime after the hub stopped
/// renewing it, never while its cancel holds its managed subscription.
#[tokio::test(start_paused = true)]
async fn a_lingering_subscription_holds_its_slot() {
    let lab = lab(Some(1)).await;
    let mut device = bare(&lab);
    add(&mut device, 2, 1, Mode::Polled).capped = true;
    device.rows[&2].shared.raise(9);
    let lifetime = Duration::from_secs(300);

    device.lingering.lapses(9);
    assert!(!device.may_subscribe(2), "an unanswered request's");
    assert!(device.lingering.uncancelled(9));
    device.lingering.cancelling(9, false);
    assert!(!device.lingering.uncancelled(9));
    device.lingering.cancelled(9, false);
    assert!(!device.may_subscribe(2), "an unanswered cancel's");
    device.lingering.cancelling(9, false);
    device.lingering.cancelled(9, true);
    assert!(device.may_subscribe(2), "an answered cancel's is gone");

    device.lingering.lapses(9);
    tokio::time::sleep(lifetime - Duration::from_secs(1)).await;
    assert!(!device.may_subscribe(2));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(device.may_subscribe(2), "lapsed");

    device.lingering.cancelling(9, true);
    tokio::time::sleep(lifetime * 2).await;
    assert!(!device.may_subscribe(2), "renewed while its cancel waits");
    device.lingering.cancelled(9, false);
    tokio::time::sleep(lifetime - Duration::from_secs(1)).await;
    assert!(!device.may_subscribe(2));
    tokio::time::sleep(Duration::from_secs(1)).await;
    device.rebalance();
    assert!(device.may_subscribe(2));
    assert!(device.lingering.held.is_empty(), "forgotten once lapsed");

    // A cancel holding its managed subscription, dropped: it lapses a
    // lifetime on.
    device.lingering.cancelling(9, true);
    device.lingering.lapses(9);
    tokio::time::sleep(lifetime).await;
    assert!(device.may_subscribe(2), "lapsed");

    // Given up: it counts, and no cancel of it goes.
    device.lingering.let_go(9, true);
    assert!(!device.may_subscribe(2) && !device.lingering.uncancelled(9));
    drop(device);
    lab.stop().await;
}

/// A following point's last lease goes just as its device gives no name:
/// it ends as any point that leaves does. A subscription of it, renewed
/// until then or one that an earlier start may have left, is cancelled, and
/// counts until that is answered. One that holds none is done.
#[tokio::test(start_paused = true)]
async fn a_point_that_leaves_as_its_device_gives_no_name_is_cancelled() {
    let lab = lab(Some(1)).await;
    let subscribed = |process: u32| {
        let low = Arc::clone(lab.client.low_level());
        async move {
            let options = ManagedCovSubscriptionOptions::default();
            let target = Station::local(&[2]);
            let managed = low
                .manage_cov_subscription(&target, process, ai(process), false, 300, options)
                .await
                .unwrap();
            let events = managed.events();
            Mode::Cov(Box::new(managed), events)
        }
    };
    let modes = [
        ("subscribed", subscribed(1).await, false, true),
        ("polled, lingers", Mode::Polled, true, true),
        ("starting, lingers", Mode::Starting, true, true),
        ("polled", Mode::Polled, false, false),
        ("starting", Mode::Starting, false, false),
    ];
    for (what, mode, lingers, cancelled) in modes {
        let mut device = bare(&lab);
        let starting = matches!(mode, Mode::Starting);
        let row = add(&mut device, 1, 0, mode);
        let point = (following(1), PointOptions::default());
        row.shared = Arc::new(Shared::new(point, (1, 0), 4, lab_at()));
        // Told as its start was out, or not yet.
        row.removing = starting;
        row.shared.stop();
        if lingers {
            device.lingering.lapses(1);
        }
        device.unconfirmed(1, Skipped::Unconfirmed);
        assert!(device.rows.is_empty(), "{what}");
        let cancels = device
            .ops
            .iter()
            .filter(|op| matches!(op, Op::Cancel { .. }));
        assert_eq!(cancels.count(), usize::from(cancelled), "{what}");
        add(&mut device, 2, 1, Mode::Polled).capped = true;
        assert_eq!(device.may_subscribe(2), !cancelled, "{what}: it counts");
        device.lingering.cancelled(1, true);
        assert!(device.may_subscribe(2), "{what}");
        drop(device);
    }
    lab.stop().await;
}

/// A point given up keeps counting what it may hold, and its removal sends
/// no cancel of it.
#[tokio::test(start_paused = true)]
async fn a_point_given_up_lets_its_subscription_lapse() {
    let lab = lab(Some(1)).await;
    let mut device = bare(&lab);
    add(&mut device, 3, 0, Mode::Polled);
    device.lingering.lapses(3);
    let seq = AtomicU64::new(0);
    let why = (Why::Unconfirmed, "given up".to_string());
    let row = device.rows.get_mut(&3).unwrap();
    give_up(row, why, &seq, LAB, &mut device.lingering);
    assert!(!device.lingering.uncancelled(3));
    add(&mut device, 4, 1, Mode::Polled).capped = true;
    assert!(!device.may_subscribe(4), "it counts");
    device.remove(3);
    assert!(device.ops.is_empty(), "no cancel");
    drop(device);
    lab.stop().await;
}

/// What a scheduler that ends leaves counts for the next one at the
/// address, each until it lapses, and no cancel of it goes.
#[tokio::test(start_paused = true)]
async fn what_may_linger_outlasts_its_scheduler() {
    let lab = lab(Some(1)).await;
    let mut device = bare(&lab);
    device.lingering.lapses(9);
    device.lingering.cancelling(8, true);
    let lifetime = Duration::from_secs(300);
    let left = std::mem::replace(
        &mut device.lingering,
        Lingering::new(lifetime, BTreeMap::new()),
    );
    let left = left.left();
    assert_eq!(left.len(), 2);
    device.lingering = Lingering::new(lifetime, left);
    add(&mut device, 2, 1, Mode::Polled).capped = true;
    assert!(!device.may_subscribe(2));
    assert!(!device.lingering.uncancelled(9));
    tokio::time::sleep(lifetime).await;
    assert!(device.may_subscribe(2));
    drop(device);
    lab.stop().await;
}

/// Under a cap, a start that may take a slot goes after the cancel queued
/// behind it; without one, the queue keeps its order.
#[tokio::test(start_paused = true)]
async fn a_start_that_may_take_a_slot_goes_after_the_cancels() {
    for (max, cancel_first) in [(Some(1), true), (None, false)] {
        let lab = lab(max).await;
        let mut device = bare(&lab);
        add(&mut device, 2, 1, Mode::Queued);
        device.ops.push_back(Op::Start(2));
        cancel(&mut device, 1);
        let job = device.launch();
        assert!(job.is_some());
        let start_waits = matches!(device.ops.front(), Some(Op::Start(2)));
        assert_eq!(start_waits, cancel_first, "{max:?}");
        assert_eq!(
            matches!(device.rows[&2].mode, Mode::Queued),
            cancel_first,
            "{max:?}"
        );
        drop((job, device));
        lab.stop().await;
    }
}

/// Probes that ended so, none lost before.
fn probed(end: ProbeEnd<u32>) -> Probed<u32> {
    let missed = Vec::new();
    Probed { missed, end }
}

/// The device's silence was found: its first wait, of 10 s, begins.
const WAIT: Duration = Duration::from_secs(10);

/// While the device is silent, its cancels wait and the other ops go; once
/// the wait is over, a probe goes before them. With no points left, a cancel
/// of a silent device is dropped, its subscription counting until it lapses.
#[tokio::test(start_paused = true)]
async fn a_cancel_waits_out_the_silence_holding_nothing_up() {
    let lab = lab(Some(1)).await;
    let mut device = bare(&lab);
    add(&mut device, 2, 1, Mode::Polled);
    device.went_silent("no answer");
    cancel(&mut device, 1);
    device.ops.push_back(Op::Locate(LAB));
    assert!(device.launch().is_some(), "the locate goes");
    assert!(matches!(device.ops.front(), Some(Op::Cancel { .. })));
    assert!(device.launch().is_none(), "the cancel waits; no probe yet");
    assert_eq!(device.ops.len(), 1);

    tokio::time::sleep(WAIT).await;
    assert!(device.launch().is_some(), "the probe goes first");
    assert_eq!(device.ops.len(), 1, "the cancel still waits");

    device.rows.clear();
    device.lingering.cancelling(1, true);
    assert!(device.launch().is_none());
    assert!(device.ops.is_empty(), "dropped: no point is left");
    assert!(
        device.lingering.held.contains_key(&1),
        "it counts until it lapses"
    );
    drop(device);
    lab.stop().await;
}

/// A start drops a cancel of its point's earlier subscription still queued
/// behind it, which would end the subscription the start makes.
#[tokio::test(start_paused = true)]
async fn a_start_drops_its_points_queued_cancel() {
    let lab = lab(None).await;
    let mut device = bare(&lab);
    add(&mut device, 1, 0, Mode::Queued);
    let shared = Arc::clone(&device.rows[&1].shared);
    let running = Running::new(&device.inner.registry);
    let target = Station::local(&[2]);
    device.ops.push_back(Op::Start(1));
    device.queue_cancel(&shared, Holder::Alone(running), target, None);
    let job = device.launch();
    assert!(job.is_some());
    assert!(device.ops.is_empty(), "its cancel is gone");
    assert_eq!(lab.hub.stats().cancelling, 0);
    drop((job, device));
    lab.stop().await;
}

/// As a silent device's wait ends with a cancel queued, a probe goes first;
/// that one unanswered, the cancel goes as the next wait ends, while an
/// answer gives the next silence's probe its turn first again.
#[tokio::test(start_paused = true)]
async fn one_probe_at_most_goes_before_a_waiting_cancel() {
    let lab = lab(Some(1)).await;
    let mut device = bare(&lab);
    add(&mut device, 2, 1, Mode::Polled);
    device.went_silent("no answer");
    cancel(&mut device, 1);
    tokio::time::sleep(WAIT).await;
    assert!(device.launch().is_some(), "the probe goes first");
    assert_eq!(device.ops.len(), 1, "the cancel waits");
    device.done(Done::Probes(probed(ProbeEnd::Silent(None))));
    assert!(device.launch().is_none(), "the next wait, twice as long");
    tokio::time::sleep(2 * WAIT).await;
    assert!(device.launch().is_some(), "the cancel goes");
    assert!(device.ops.is_empty(), "the cancel went, not a probe");

    cancel(&mut device, 1);
    assert!(device.launch().is_some(), "the probe goes first");
    assert_eq!(device.ops.len(), 1, "the cancel waits");
    let value = Ok(Bytes::from_static(&[0x44, 0, 0, 0, 0]));
    device.done(Done::Probes(probed(ProbeEnd::Answered(2, value))));
    assert!(!device.line.is_silent(), "the device answers");
    device.went_silent("no answer");
    tokio::time::sleep(WAIT).await;
    assert!(device.launch().is_some(), "the next one's probe goes first");
    assert_eq!(device.ops.len(), 1, "the cancel waits again");
    drop(device);
    lab.stop().await;
}

/// Only a cancel the device left unanswered raises a doubt of it, which a
/// probe settles before anything else goes: one never sent doesn't.
#[tokio::test(start_paused = true)]
async fn a_cancel_left_unanswered_is_followed_by_a_probe() {
    let lab = lab(Some(1)).await;
    let mut device = bare(&lab);
    add(&mut device, 2, 1, Mode::Polled);
    device.schedule.read_first(Instant::now(), WAIT);
    let ended = |device: &mut Device<TestTransport>, end| {
        cancel(device, 1);
        let Some(Op::Cancel { holder, .. }) = device.ops.pop_front() else {
            panic!("the cancel queued");
        };
        device.done(Done::Cancelled(1, holder, end));
    };
    ended(&mut device, CancelEnd::Unsent);
    assert!(device.launch().is_none(), "nothing went out unanswered");
    ended(&mut device, CancelEnd::Unanswered);
    assert!(!device.line.is_silent(), "its object may be why");
    cancel(&mut device, 1);
    assert!(device.launch().is_some(), "the probe");
    assert_eq!(device.ops.len(), 1, "before the next cancel");
    device.done(Done::Probes(probed(ProbeEnd::Silent(None))));
    assert!(device.line.is_silent(), "left unanswered too");
    drop(device);
    lab.stop().await;
}
