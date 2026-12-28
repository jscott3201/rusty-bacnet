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
    let (slot, _) = hub.inner.registry.table().device(&station(n), new);
    Arc::clone(&slot.contact)
}

/// The same router as in the last announcement from there is no news of the
/// others' way, which a request of theirs may have learnt since. After
/// announcements were missed it is, as one of those may have named another.
#[tokio::test(start_paused = true)]
async fn the_first_announcement_after_missed_ones_shows_the_way() {
    let lab = Lab::start(WatchOptions::default()).await;
    let [one, two] = [1, 2].map(|n| contact(&lab.hub, n));
    one.learn(&router(8));
    let registry = &lab.hub.inner.registry;
    registry.announced_through(&station(2), &router(9));
    assert_eq!(
        [&one, &two].map(|c| c.router()),
        [9, 9].map(|n| Some(router(n)))
    );
    one.learn(&router(8));
    registry.announced_through(&station(2), &router(9));
    assert_eq!(one.router(), Some(router(8)));
    registry.missed_routers();
    registry.announced_through(&station(2), &router(9));
    assert_eq!(one.router(), Some(router(9)));
    drop((one, two));
    lab.stop().await;
}
