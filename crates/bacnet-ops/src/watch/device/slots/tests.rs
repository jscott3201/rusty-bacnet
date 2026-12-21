//! The slot rules on a scheduler built bare beside the lab's hub (#3138): a
//! start keeps its slot until it ends, a held point while it may be
//! subscribed, and a start that may take a slot goes after the cancels
//! queued, waiting out the device's backoff with them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bacnet_client::client::Station;
use bacnet_transport::test_transport::TestTransport;
use tokio::time::Instant;

use super::super::super::PointOptions;
use super::super::super::hub::WatchOptions;
use super::super::super::shared::{DeviceSlot, Running, Shared};
use super::super::super::test_lab::{Lab, ai, lab_at, object};
use super::super::{Device, Holder, Mode, Op, Row};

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
        backoff: Duration::ZERO,
        retry_at: None,
        last_polled: None,
        checking: None,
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
        maybe_subscribed: false,
        resubscribe: None,
        capped: false,
        checked: None,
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

/// A start keeps its slot until it ends, its point removed meanwhile; a
/// point held while the device says which it is keeps its slot, ahead of
/// any rank, while its start may have subscribed, and lets it go once it
/// can't have.
#[tokio::test(start_paused = true)]
async fn a_start_and_a_held_subscription_keep_their_slots() {
    let lab = lab(Some(1)).await;
    let mut device = bare(&lab);
    add(&mut device, 1, 0, Mode::Starting).removing = true;
    add(&mut device, 2, 1, Mode::Polled).capped = true;
    assert!(!device.may_subscribe(2), "the start may still subscribe");

    let held = device.rows.get_mut(&1).unwrap();
    held.mode = Mode::Held;
    held.removing = false;
    held.maybe_subscribed = true;
    device.rows[&2].shared.raise(9);
    assert!(device.may_subscribe(1));
    assert!(!device.may_subscribe(2), "a held subscription outranks any");

    device.rows.get_mut(&1).unwrap().maybe_subscribed = false;
    assert!(device.may_subscribe(2), "held, it asked for nothing");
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

/// While the device backs off, a cancel that a start taking a slot waits
/// for is held, the start with it, until the backoff ends; a cancel no
/// such start waits for ends unsent, as before.
#[tokio::test(start_paused = true)]
async fn a_cancel_a_slot_waits_for_outlasts_the_backoff() {
    let lab = lab(Some(1)).await;
    let mut device = bare(&lab);
    device.retry_at = Some(Instant::now() + Duration::from_secs(10));
    add(&mut device, 2, 1, Mode::Queued);
    cancel(&mut device, 1);
    device.ops.push_back(Op::Start(2));
    assert!(device.launch().is_none(), "held");
    assert_eq!(device.ops.len(), 2);
    assert!(matches!(device.rows[&2].mode, Mode::Queued));

    tokio::time::sleep(Duration::from_secs(11)).await;
    let job = device.launch();
    assert!(job.is_some(), "the cancel goes");
    assert!(matches!(device.ops.front(), Some(Op::Start(2))));
    drop(job);

    device.ops.clear();
    device.retry_at = Some(Instant::now() + Duration::from_secs(10));
    cancel(&mut device, 1);
    assert!(device.launch().is_none());
    assert!(device.ops.is_empty(), "dropped: no start waits for it");
    drop(device);
    lab.stop().await;
}
