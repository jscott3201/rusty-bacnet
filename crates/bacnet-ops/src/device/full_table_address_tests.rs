//! Devices named by their address with the client's discovery table filled
//! by one station (#3248). One on this network needs no row: a handle and a
//! watch work as with room. One behind a router needs its row, which names
//! the router: with the row they work, and without it a handle says that
//! the table is full, not that the station is silent. On the handle tests'
//! bus, with paused time.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bacnet_encoding::apdu::Apdu;
use bacnet_transport::test_transport::{SendMode, TestTransport};
use bacnet_types::enums::{ConfirmedServiceChoice, UnconfirmedServiceChoice};
use bacnet_types::error::Error;

use super::first_contact_tests::lab_with;
use super::full_table_tests::{fill, fill_reserve, watched_on};
use super::routed_tests::Routed;
use super::test_bus::{
    Bus, N, at, mac, name_of, past_provisional, requests, server, settle, stop, who_is,
};
use super::*;
use crate::inventory::InventoryOptions;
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
        matches!(&error, OpsError::NoRoomForRoute { address } if *address == far()),
        "{error:?}"
    );
    assert!(!error.failed_locally() && !error.unreachable(), "{error:?}");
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
    assert!(client.answer_dropped_recently(&far()));

    // The watch's own note still says only that the table knows no router
    // to the network: it doesn't name the full table yet.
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
    // The table is full now, and still nothing was dropped for it.
    assert!(client.unanswered_recently(&silent));
    assert!(!client.answer_dropped_recently(&silent));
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
    assert!(client.answer_dropped_recently(&far()), "what it met");
    client.device(FAR).await.unwrap();
    lab.stop().await;
}

/// What the link of [`refusing`] says of the send it refuses, as a B/IP
/// foreign device with no room to hold a broadcast does.
const REFUSED: &str = "no room to hold a broadcast until registration";

/// Station 1 of `near`, whose link refuses the Who-Is that `turn` counts
/// down to: the next at 1, and none at 0.
fn refusing(near: &Arc<Bus>, turn: Arc<AtomicUsize>) -> TestTransport {
    TestTransport::builder()
        .inner(near.port(1))
        .unicast(SendMode::Forward)
        .broadcast(SendMode::Forward)
        .on_send(move |frame| {
            let who_is = frame.broadcast
                && matches!(frame.apdu(), Apdu::UnconfirmedRequest(request)
                    if request.service_choice == UnconfirmedServiceChoice::WHO_IS);
            // At 0 it wraps, which no test counts down from.
            let refused = who_is && turn.fetch_sub(1, Ordering::SeqCst) == 1;
            async move {
                match refused {
                    true => Err(Error::limit_reached(REFUSED)),
                    false => Ok(()),
                }
            }
        })
        .build()
}

/// The link refuses one of the lookup's own Who-Is for want of room, the
/// one to the station or the one to its network after it: the caller gets
/// the link's error, not the table's, though the table is full and dropped
/// the answer to the first. It is no miss, so the station is asked again at
/// once.
#[tokio::test(start_paused = true)]
async fn a_who_is_that_cannot_be_sent_keeps_the_links_error() {
    for nth in [1, 2] {
        let turn = Arc::new(AtomicUsize::new(0));
        let lab = Routed::new(|near| refusing(near, Arc::clone(&turn))).await;
        let (client, low) = (&lab.client, lab.client.low_level());
        fill(&lab.near, low).await;
        lab.sent.clear();
        turn.store(nth, Ordering::SeqCst);
        let error = client.device(FAR).await.map(drop).unwrap_err();
        assert!(
            matches!(&error, OpsError::Client(Error::LimitReached(why))
                if why.to_string() == REFUSED),
            "{nth}: {error:?}"
        );
        assert_eq!(who_is(&lab.sent), nth);
        assert!(!client.unanswered_recently(&far()));
        assert!(!client.answer_dropped_recently(&far()));

        assert_full(client.device(FAR).await);
        lab.stop().await;
    }
}

/// A handle pinned to a station whose row went has no route to it. With
/// room in the table it says that the client doesn't know the station; with
/// the table full, that this is why, for each read and a write alike. Nothing
/// is sent. A handle following an instance finds its device as ever, as the
/// table keeps room for that answer, and doesn't blame the table when the
/// device is gone.
#[tokio::test(start_paused = true)]
async fn a_pinned_handle_whose_row_went_names_the_full_table() {
    let mut lab = Routed::new(|near| near.port(1)).await;
    let found = lab.discover().await;
    let on_two = lab.servers.remove(0);
    let (client, low) = (&lab.client, lab.client.low_level());
    let pinned = client.device(FAR).await.unwrap();
    let found = found.iter().find(|one| one.address == far()).unwrap();
    // This one knows its instance without asking.
    let listed = client.device(found).await.unwrap();
    let following = client.device("2:1001").await.unwrap();
    assert!(!pinned.follows() && following.follows());
    past_provisional().await;

    low.clear_devices().await;
    let error = name_of(&pinned).await.unwrap_err();
    assert!(
        matches!(&error, OpsError::UnknownDevice { asked: None, .. }),
        "{error:?}"
    );
    fill(&lab.near, low).await;
    lab.sent.clear();
    let options = InventoryOptions::new();
    assert_full(name_of(&pinned).await);
    assert_full(pinned.write("ai:1 oos", "true", None).await);
    assert_full(pinned.read_many(["ai:1 pv"]).await);
    assert_full(listed.point_records(["ai:1"], &options).await);
    assert_full(listed.inventory(&options).await);
    assert!(lab.sent.is_empty());

    assert_eq!(name_of(&following).await.unwrap(), "on two");
    assert_eq!(name_of(&pinned).await.unwrap(), "on two", "its row is back");

    stop(vec![on_two]).await;
    low.clear_devices().await;
    fill(&lab.near, low).await;
    // Another device's I-Am is dropped meanwhile. The following handle's
    // own would have had room, so its device is silent.
    let drops = client.device_table_drops();
    let other = async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        lab.near.i_am_from(3, Some((9, &[1])), 3_999_999);
    };
    let (read, ()) = tokio::join!(name_of(&following), other);
    let error = read.unwrap_err();
    assert!(
        matches!(&error, OpsError::UnknownDevice { .. }),
        "{error:?}"
    );
    assert_eq!(client.device_table_drops(), drops + 1);
    assert_full(name_of(&pinned).await);
    lab.stop().await;
}

/// The same with another station that claims the handle's instance, and
/// answers as it, in the table: the answer that found no room isn't taken
/// for the silence of the handle's own station (#2833), so the handle stays,
/// and reads there once there is room.
#[tokio::test(start_paused = true)]
async fn a_dropped_answer_moves_no_following_handle() {
    let mut lab = Routed::new(|near| near.port(1)).await;
    lab.discover().await;
    let following = lab.client.device("3:1001").await.unwrap();
    let six = DeviceAddress::new(3, &mac(6)).unwrap();
    assert_eq!(following.address(), six);
    lab.servers
        .push(server(lab.three.port(8), N, "impostor").await);
    tokio::time::sleep(Duration::from_secs(30)).await;
    let low = lab.client.low_level();
    low.clear_devices().await;
    lab.near.i_am_from(254, Some((3, &mac(8))), N);
    settle().await;
    fill(&lab.near, low).await;
    fill_reserve(&lab.near, low, 0).await;

    let error = name_of(&following).await.unwrap_err();
    assert!(
        matches!(&error, OpsError::NoRoomForRoute { address } if *address == six),
        "{error:?}"
    );
    assert_eq!(following.address(), six);
    low.clear_devices().await;
    lab.near.i_am_from(254, Some((3, &mac(8))), N);
    settle().await;
    assert_eq!(name_of(&following).await.unwrap(), "on three");
    assert_eq!(following.address(), six);
    lab.stop().await;
}

/// The rows the table keeps for the answer of a device asked for by its
/// instance are taken too. A handle following it whose row went looks for
/// it, and as the answer finds no room the error names the table. Once the
/// device is gone nothing is dropped, and it is unknown as ever.
#[tokio::test(start_paused = true)]
async fn a_following_handle_whose_devices_answer_found_no_room_says_so() {
    let mut lab = Routed::new(|near| near.port(1)).await;
    lab.discover().await;
    let on_two = lab.servers.remove(0);
    let (client, low) = (&lab.client, lab.client.low_level());
    let following = client.device("2:1001").await.unwrap();
    // Its placement's own Who-Is holds room for 30 s, and the place is
    // provisional for less.
    tokio::time::sleep(Duration::from_secs(30)).await;
    low.clear_devices().await;
    fill(&lab.near, low).await;
    fill_reserve(&lab.near, low, 0).await;

    lab.sent.clear();
    assert_full(name_of(&following).await);
    assert_eq!(who_is(&lab.sent), 2, "to the station, then to its network");
    stop(vec![on_two]).await;
    let error = name_of(&following).await.unwrap_err();
    assert!(
        matches!(&error, OpsError::UnknownDevice { .. }),
        "{error:?}"
    );
    lab.stop().await;
}

/// The device really moved, to a station the table holds a row for, and
/// another device's I-Am is dropped while the handle asks for its old one
/// (#2833): that may have been its answer, so the read fails as for want of
/// room, once both Who-Is were given their time, and the handle stays. The
/// first read during which nothing is dropped finds the old station silent
/// and moves, the table as full as before.
#[tokio::test(start_paused = true)]
async fn a_device_that_moved_is_followed_once_no_answer_is_dropped() {
    let mut lab = Routed::new(|near| near.port(1)).await;
    lab.discover().await;
    let following = lab.client.device("3:1001").await.unwrap();
    let (six, eight) = (following.address(), DeviceAddress::new(3, &mac(8)).unwrap());
    let old = lab.servers.remove(1);
    stop(vec![old]).await;
    lab.servers
        .push(server(lab.three.port(8), N, "moved").await);
    tokio::time::sleep(Duration::from_secs(30)).await;
    let low = lab.client.low_level();
    low.clear_devices().await;
    lab.near.i_am_from(254, Some((3, &mac(8))), N);
    settle().await;
    fill(&lab.near, low).await;
    fill_reserve(&lab.near, low, 0).await;

    for _ in 0..2 {
        let other = async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            lab.near.i_am_from(3, Some((9, &[1])), 3_999_999);
        };
        let from = tokio::time::Instant::now();
        let (read, ()) = tokio::join!(name_of(&following), other);
        let error = read.unwrap_err();
        assert!(
            matches!(&error, OpsError::NoRoomForRoute { address } if *address == six),
            "{error:?}"
        );
        let took = from.elapsed().as_secs();
        assert!((3..=6).contains(&took), "{took} s");
        assert_eq!(following.address(), six);
    }
    assert_eq!(name_of(&following).await.unwrap(), "moved");
    assert_eq!(following.address(), eight);
    assert!(low.device_table_full());
    lab.stop().await;
}
