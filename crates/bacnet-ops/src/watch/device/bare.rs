//! A scheduler built bare beside the lab's hub, for the tests of its rules
//! one step at a time.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bacnet_client::client::{ManagedCovSubscriptionOptions, Station};
use bacnet_transport::test_transport::TestTransport;

use super::super::PointOptions;
use super::super::hub::{Phase, Source, WatchOptions};
use super::super::shared::{DeviceSlot, Running, Shared};
use super::super::test_lab::{Lab, ai, lab_at, object};
use super::presence::Line;
use super::slots::Lingering;
use super::{Device, Mode, Row};
use crate::client::contact::Contact;

/// A lab whose hub subscribes at most `max` points of a device, or any
/// number with `None`.
pub(super) async fn lab(max: Option<usize>) -> Lab {
    let options = WatchOptions {
        max_subscriptions: max,
        ..WatchOptions::default()
    };
    Lab::start(options).await
}

/// A scheduler at the lab device's address with no points.
pub(super) fn bare(lab: &Lab) -> Device<TestTransport> {
    let contact = Contact::of(lab.client.low_level(), lab_at());
    let slot = Arc::new(DeviceSlot::new(contact, None));
    Device {
        inner: Arc::clone(&lab.hub.inner),
        address: lab_at(),
        line: Line::new(slot.contact.tries()),
        slot,
        locating: BTreeSet::new(),
        ids: Default::default(),
        restarts: Default::default(),
        moves: Default::default(),
        rows: BTreeMap::new(),
        ops: VecDeque::new(),
        calls: Default::default(),
        schedule: Default::default(),
        checking: None,
        lingering: Lingering::new(Duration::from_secs(300), BTreeMap::new()),
        splits: Default::default(),
        search: Default::default(),
        service: Default::default(),
        exact: None,
    }
}

/// The entry of AI `process`, the hub's `order`th point.
pub(super) fn entry(process: u32, order: u64) -> Arc<Shared> {
    let point = (object(ai(process)), PointOptions::default());
    Arc::new(Shared::new(point, (process, order), 4, lab_at()))
}

/// Add AI `process`'s point, the hub's `order`th, to `device` in `mode`.
pub(super) fn add(
    device: &mut Device<TestTransport>,
    process: u32,
    order: u64,
    mode: Mode,
) -> &mut Row {
    add_point(device, entry(process, order), mode)
}

/// Add the point of `shared` to `device` in `mode`.
pub(super) fn add_point(
    device: &mut Device<TestTransport>,
    shared: Arc<Shared>,
    mode: Mode,
) -> &mut Row {
    let process = shared.process;
    let row = Row {
        shared,
        running: Running::new(&device.inner.registry),
        mode,
        removing: false,
        moved: None,
        unsaid: false,
        resubscribe: None,
        capped: false,
        checked: None,
        suspected: None,
        silenced: None,
        alone: Default::default(),
        again: Default::default(),
    };
    device.rows.insert(process, row);
    device.rows.get_mut(&process).unwrap()
}

/// Add AI `process`'s point to `device`, subscribed and live.
pub(super) async fn subscribed(lab: &Lab, device: &mut Device<TestTransport>, process: u32) {
    let client = Arc::clone(lab.client.low_level());
    let options = ManagedCovSubscriptionOptions::default();
    let station = Station::local(&[2]);
    let managed = client
        .manage_cov_subscription(&station, process, ai(process), false, 300, options)
        .await
        .unwrap();
    let events = managed.events();
    let mode = Mode::Cov(Box::new(managed), events);
    let row = add(device, process, u64::from(process), mode);
    let (seq, shared) = (&lab.hub.inner.registry.seq, &row.shared);
    shared.set_state(seq, Some(Source::Cov), Phase::Live, None);
}
