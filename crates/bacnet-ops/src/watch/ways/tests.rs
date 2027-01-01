//! Which announcements show another way to the devices of a network (#3188).

use std::sync::Arc;

use bacnet_types::MacAddr;

use crate::DeviceAddress;
use crate::client::contact::Contact;
use crate::watch::hub::{Hub, WatchOptions};
use crate::watch::test_lab::Lab;

fn router(n: u8) -> MacAddr {
    MacAddr::from_slice(&[n])
}

fn station(n: u8) -> DeviceAddress {
    DeviceAddress::new(5, &[n]).unwrap()
}

/// Device `n`'s contact on `hub`, which has no scheduler for it.
fn contact<T: bacnet_transport::port::TransportPort>(hub: &Hub<T>, n: u8) -> Arc<Contact> {
    let new = || Contact::of(hub.inner.client.low_level(), station(n));
    let (slot, _) = hub.inner.registry.table().device((&station(n), None), new);
    Arc::clone(&slot.contact)
}

/// The way kept for a device is the one of its last answer, or of an
/// announcement since: its own, or another device's there. A row that names
/// another router shows nothing until a request that way is answered, but for
/// a device there is no way to yet.
#[tokio::test(start_paused = true)]
async fn an_answer_or_an_announcement_shows_the_way_and_a_row_doesnt() {
    let lab = Lab::start(WatchOptions::default()).await;
    let [one, two] = [1, 2].map(|n| contact(&lab.hub, n));
    let registry = &lab.hub.inner.registry;
    let kept = || [&one, &two].map(|contact| contact.router());
    let routers = |numbers: [u8; 2]| numbers.map(|n| Some(router(n)));

    // None is known for the first, so that announcement is no way to it.
    registry.announced_through(&station(2), &router(7));
    assert_eq!(kept(), [None, Some(router(7))]);
    one.goes_by(&router(8));
    one.goes_by(&router(9));
    two.goes_by(&router(9));
    assert_eq!(kept(), routers([9, 7]));
    one.answered();
    one.goes_by(&router(8));
    assert_eq!(kept(), routers([9, 7]));
    two.answered();
    assert_eq!(kept(), routers([9, 9]));

    // The last announcement there named that one, and the others answered by
    // another since.
    registry.announced_through(&station(2), &router(7));
    assert_eq!(kept(), routers([7, 7]));
    registry.announced_through(&station(2), &router(7));
    assert_eq!(kept(), routers([7, 7]));
    drop((one, two));
    lab.stop().await;
}

/// After announcements were missed the next one is news, whichever router it
/// names: one of those may have named another.
#[tokio::test(start_paused = true)]
async fn the_first_announcement_after_missed_ones_shows_the_way() {
    let lab = Lab::start(WatchOptions::default()).await;
    let [one, two] = [1, 2].map(|n| contact(&lab.hub, n));
    one.learn(&router(8));
    let registry = &lab.hub.inner.registry;
    registry.announced_through(&station(2), &router(9));
    assert_eq!(one.router(), Some(router(9)));
    one.learn(&router(8));
    registry.announced_through(&station(2), &router(9));
    assert_eq!(one.router(), Some(router(8)));
    registry.missed_routers();
    registry.announced_through(&station(2), &router(9));
    assert_eq!(one.router(), Some(router(9)));
    drop((one, two));
    lab.stop().await;
}
