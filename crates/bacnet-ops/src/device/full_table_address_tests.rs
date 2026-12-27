//! Devices named by their address with the client's discovery table filled
//! by one station (#3248). One on this network needs no row: a handle and a
//! watch work as with room. One behind a router needs its row, which names
//! the router: with the row they work, and without it a handle says that
//! the table is full, not that the station is silent. On the handle tests'
//! bus, with paused time.

use std::time::Duration;

use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::Error;

use super::first_contact_tests::lab_with;
use super::full_table_tests::{fill, watched_on};
use super::routed_tests::Routed;
use super::test_bus::{at, mac, name_of, requests, settle, stop, who_is};
use super::*;
use crate::watch::{Binding, State};

/// Station 5 of network 2, behind the router.
const FAR: &str = "2:0x0A000005BAC0";

fn far() -> DeviceAddress {
    DeviceAddress::new(2, &mac(5)).unwrap()
}

/// `made` failed for want of room in the table, and says so of [`FAR`].
fn assert_full<D>(made: Result<D, OpsError>) {
    let error = made.map(drop).expect_err("no row, no route");
    assert!(
        matches!(error, OpsError::Client(Error::LimitReached(_))),
        "{error:?}"
    );
    let text = error.to_string();
    assert!(text.contains(FAR), "{text}");
    assert!(text.contains("the discovery table is full"), "{text}");
}

/// A handle and a watch on a device on this network, by its address: the
/// table holds no row for it before or after, and nobody is asked for one.
#[tokio::test(start_paused = true)]
async fn a_local_address_needs_no_row() {
    let (bus, client, sent, servers) = lab_with(true, false).await;
    let low = client.low_level();
    fill(&bus, low).await;
    let device = client.device(at(2)).await.unwrap();
    assert_eq!(device.instance(), None, "no row says");
    assert_eq!(name_of(&device).await.unwrap(), "A");

    let update = watched_on(&client, Binding::At(at(2))).await;
    assert!(update.value.is_some(), "{update:?}");
    assert_eq!(who_is(&sent), 0);
    assert!(low.get_device_at(0, at(2).mac()).await.is_none());
    settle().await;
    stop(servers).await;
}

/// A handle and a watch on a station behind a router, whose row the table
/// held before it filled: the row is the route, so nothing is asked.
#[tokio::test(start_paused = true)]
async fn a_routed_address_works_while_the_table_holds_its_row() {
    let lab = Routed::new(|near| near.port(1)).await;
    lab.discover().await;
    fill(&lab.near, lab.client.low_level()).await;
    lab.sent.clear();
    let device = lab.client.device(FAR).await.unwrap();
    assert_eq!(name_of(&device).await.unwrap(), "on two");
    let update = watched_on(&lab.client, Binding::At(far())).await;
    assert!(update.value.is_some(), "{update:?}");
    assert_eq!(who_is(&lab.sent), 0);
    settle().await;
    lab.stop().await;
}

/// With no row the station is asked for, and its answers find no room: the
/// handle fails with that as its cause, and a watch reads nothing. The miss
/// is remembered while the table stays full, so a caller that fails fast
/// doesn't ask for each request; with room again the station is worth asking
/// at once, and is found.
#[tokio::test(start_paused = true)]
async fn a_routed_address_without_a_row_names_the_full_table() {
    let lab = Routed::new(|near| near.port(1)).await;
    let (client, low) = (&lab.client, lab.client.low_level());
    fill(&lab.near, low).await;
    lab.sent.clear();
    assert_full(client.device(FAR).await);
    assert_eq!(who_is(&lab.sent), 2, "to the station, then to its network");
    assert!(client.unanswered_recently(&far()));

    let update = watched_on(client, Binding::At(far())).await;
    assert!(
        matches!(update.state, State::Unreachable { .. }),
        "{update:?}"
    );
    let read = ConfirmedServiceChoice::READ_PROPERTY;
    assert_eq!(requests(&lab.sent, read, 254), 0, "nothing to the router");

    low.clear_devices().await;
    assert!(!client.unanswered_recently(&far()));
    let device = client.device(FAR).await.unwrap();
    assert_eq!(name_of(&device).await.unwrap(), "on two");
    settle().await;
    lab.stop().await;
}

/// A station that answers nothing is silent, the table full or not: no I-Am
/// was dropped while it was asked for (#3253), as the one other device on
/// its network has a row. The miss counts for its whole time, whatever
/// becomes of the table.
#[tokio::test(start_paused = true)]
async fn a_silent_routed_station_is_unknown_with_the_table_full() {
    let lab = Routed::new(|near| near.port(1)).await;
    let (client, low) = (&lab.client, lab.client.low_level());
    lab.discover().await;
    fill(&lab.near, low).await;
    let silent = DeviceAddress::new(2, &mac(9)).unwrap();
    let error = client.device(silent.clone()).await.map(drop).unwrap_err();
    assert!(
        matches!(&error, OpsError::UnknownDevice { asked: Some(_), .. }),
        "{error:?}"
    );
    assert!(client.unanswered_recently(&silent));
    low.clear_devices().await;
    assert!(client.unanswered_recently(&silent));
    lab.stop().await;
}

/// The table was full while the station answered, and has room before the
/// lookup ends: the error still names it, and the station may be asked
/// again at once.
#[tokio::test(start_paused = true)]
async fn a_table_full_for_part_of_a_lookup_is_named() {
    let lab = Routed::new(|near| near.port(1)).await;
    let (client, low) = (&lab.client, lab.client.low_level());
    fill(&lab.near, low).await;
    let room = async {
        // Past both Who-Is, 3 s apart, and their answers.
        tokio::time::sleep(crate::client::RESOLVE_WAIT + Duration::from_secs(1)).await;
        low.clear_devices().await;
    };
    let (made, ()) = tokio::join!(client.device(FAR), room);
    assert_full(made);
    assert!(!low.device_table_full());
    assert!(!client.unanswered_recently(&far()));
    client.device(FAR).await.unwrap();
    lab.stop().await;
}
