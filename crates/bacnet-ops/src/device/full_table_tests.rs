//! A placement by instance with the client's discovery table filled by one
//! station (#2833): the device's answer to the placement's own Who-Is
//! still gets a row, so the device is placed and read; with no row left for
//! it the placement fails as before (`who_is_first_tests`). On the handle
//! tests' bus, with paused time.

use std::sync::Arc;
use std::time::Duration;

use bacnet_client::client::{BACnetClient, Broadcast};
use bacnet_server::server::BACnetServer;
use bacnet_services::who_is::DeviceInstanceRange;
use bacnet_transport::test_transport::{SendLog, TestTransport};
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType};
use bacnet_types::primitives::ObjectIdentifier;

use super::first_contact_tests::{lab_with, writes};
use super::test_bus::{Bus, N, at, mac, name_of, past_provisional, requests, settle, stop, who_is};
use super::*;
use crate::Scope;
use crate::client::{Discover, RESOLVE_WAIT, ResolveScope};
use crate::device::{Look, place_instance};
use crate::limits::RequestLimits;
use crate::watch::{Binding, Point, State, Update, Watched};

const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;

/// Announce, through station 3 as a router to network 7, as many devices
/// as the table takes.
pub(super) async fn fill(bus: &Bus, low: &BACnetClient<TestTransport>) {
    let mut n = 0u32;
    while !low.device_table_full() {
        for _ in 0..200 {
            n += 1;
            bus.i_am_from(3, Some((7, &n.to_be_bytes())), 200_000 + n);
        }
        settle().await;
    }
}

/// Take the rows the table keeps for answers too, all but `left`: the
/// client looks for 256 instances, and station 3 answers each from four
/// forged addresses. Then let the time those lookups count for pass, so the
/// next is noted.
pub(super) async fn fill_reserve(bus: &Bus, low: &BACnetClient<TestTransport>, left: usize) {
    let mut free = 1_024 - left;
    for instance in 300_000..300_256 {
        let range = DeviceInstanceRange::single(instance).unwrap();
        low.who_is(Broadcast::Local, Some(range)).await.unwrap();
        for _ in 0..free.min(4) {
            free -= 1;
            bus.i_am_from(3, Some((8, &(free as u32).to_be_bytes())), instance);
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(low.discovered_devices().await.len(), 5_120 - left);
    tokio::time::sleep(Duration::from_secs(30)).await;
}

fn look() -> Option<Look> {
    Some(Look {
        scope: Scope::Local,
        wait: RESOLVE_WAIT,
    })
}

/// One station fills the table; the device, quiet until asked, answers the
/// placement's Who-Is and is placed and read, by a handle and by the
/// low-level placement. The forged claim to its instance the table holds,
/// when it holds one, is asked beside it as in a table with room.
#[tokio::test(start_paused = true)]
async fn a_device_is_placed_and_read_with_the_table_full() {
    for forged in [false, true] {
        let (bus, client, sent, servers) = lab_with(true, false).await;
        if forged {
            bus.i_am(3, N);
        }
        let low = client.low_level();
        fill(&bus, low).await;
        assert!(low.get_device_at(0, at(2).mac()).await.is_none());

        let device = client.device(N).await.unwrap();
        assert_eq!(device.address(), at(2));
        assert_eq!(name_of(&device).await.unwrap(), "A");
        assert_eq!(who_is(&sent), 1);
        assert_eq!(requests(&sent, READ, 3), usize::from(forged));

        let limits = RequestLimits::new(0);
        let placed = place_instance(low, &limits, N, None, look(), &|_| None)
            .await
            .unwrap()
            .placed;
        assert_eq!(placed.unwrap(), at(2));
        assert_eq!(low.discovered_devices().await.len(), 4_097);
        stop(servers).await;
    }
}

/// A device that answers nothing isn't there, whatever the table holds: no
/// answer was dropped, so the lookup says it found none.
#[tokio::test(start_paused = true)]
async fn a_silent_device_is_unknown_with_the_table_full() {
    let (bus, client, _, servers) = lab_with(false, false).await;
    let low = client.low_level();
    fill(&bus, low).await;
    let error = client.device(N).await.unwrap_err();
    assert!(
        matches!(&error, OpsError::UnknownDevice { asked: Some(_), .. }),
        "{error:?}"
    );
    let limits = RequestLimits::new(0);
    let placement = place_instance(low, &limits, N, None, look(), &|_| None)
        .await
        .unwrap();
    assert!(
        matches!(placement.placed, Err(OpsError::UnknownDevice { .. })),
        "{placement:?}"
    );
    stop(servers).await;
}

/// Station 3 answers the placement's Who-Is from five forged addresses
/// before the device does: four take a row, and as an answer was dropped the
/// placement fails with nothing asked, for a handle and for the low-level
/// placement. The next placement, the device answering first, finds it: the
/// drop before isn't held against it.
#[tokio::test(start_paused = true)]
async fn a_dropped_answer_fails_the_placement_that_asked_and_no_later_one() {
    for handle in [true, false] {
        let (bus, client, sent, servers) = lab_with(true, false).await;
        let low = client.low_level();
        fill(&bus, low).await;
        bus.silence(2);
        let forge = async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            for n in 1..=5u8 {
                bus.i_am_from(3, Some((9, &[n])), N);
            }
        };
        let limits = RequestLimits::new(0);
        let place = async {
            match handle {
                true => client.device(N).await.map(|device| device.address()),
                false => {
                    let placement = place_instance(low, &limits, N, None, look(), &|_| None);
                    placement.await.unwrap().placed
                }
            }
        };
        let (placed, ()) = tokio::join!(place, forge);
        assert!(
            matches!(placed, Err(OpsError::TableFull { instance: N })),
            "{placed:?}"
        );
        assert_eq!(low.discovered_devices().await.len(), 4_100);
        assert!(
            !sent
                .unicasts()
                .iter()
                .any(|frame| frame.mac.as_slice() == mac(3)),
            "nothing asked"
        );

        bus.unsilence(2);
        settle().await;
        let device = client.device(N).await.unwrap();
        assert_eq!(name_of(&device).await.unwrap(), "A");
        stop(servers).await;
    }
}

/// The room is kept for 30 seconds after the Who-Is: a placement whose
/// clone waits longer than that fails as full, one that waits less doesn't.
#[tokio::test(start_paused = true)]
async fn a_wait_past_thirty_seconds_fails_with_the_table_full() {
    for (wait, placed) in [(29, true), (31, false)] {
        let (bus, client, _, servers) = lab_with(true, false).await;
        bus.i_am(2, N);
        fill(&bus, client.low_level()).await;
        // A Who-Is beyond this network gives its answers the whole wait.
        let client = client
            .with_resolve_wait(Some(Duration::from_secs(wait)))
            .with_resolve_scope(ResolveScope::Global);
        match client.device(N).await {
            Ok(device) => assert!(placed && device.address() == at(2)),
            Err(OpsError::TableFull { instance: N }) => assert!(!placed),
            Err(error) => panic!("{wait} s: {error:?}"),
        }
        stop(servers).await;
    }
}

/// The first update that says how a watch following the instance goes.
async fn watched(client: &Client<TestTransport>) -> Update {
    let device = Binding::Follows {
        instance: N,
        network: None,
    };
    watched_on(client, device).await
}

/// The first update that says how a watch of a point on `device` goes.
pub(super) async fn watched_on(client: &Client<TestTransport>, device: Binding) -> Update {
    let point = Point {
        device,
        object: ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap(),
        watched: Watched::Object,
    };
    let mut watch = client.watch([point]).unwrap();
    loop {
        let update = tokio::time::timeout(Duration::from_secs(10), watch.next())
            .await
            .expect("an update")
            .expect("the watch goes on");
        if update.state != State::Starting {
            return update;
        }
    }
}

/// A watch following the instance settles its place in a full table as a
/// handle does, and reads the point. With no row left for the device's
/// answer nothing is watched on the claim the table holds, station 3's, and
/// nothing is asked there.
#[tokio::test(start_paused = true)]
async fn a_watch_by_instance_reads_with_the_table_full_while_a_row_is_left() {
    for left in [true, false] {
        let (bus, client, sent, servers) = lab_with(true, true).await;
        bus.i_am(if left { 2 } else { 3 }, N);
        if left {
            bus.silence(3);
        }
        fill(&bus, client.low_level()).await;
        if !left {
            fill_reserve(&bus, client.low_level(), 0).await;
        }
        let update = watched(&client).await;
        assert_eq!(update.value.is_some(), left, "{update:?}");
        if !left {
            assert!(
                matches!(update.state, State::Unreachable { .. }),
                "{update:?}"
            );
        }
        assert_eq!(requests(&sent, READ, 3), 0);
        settle().await;
        stop(servers).await;
    }
}

/// A watch on an instance whose place the application registered by hand
/// asks nothing first, so a full table loses it no answer: it reads there.
#[tokio::test(start_paused = true)]
async fn a_watch_on_a_registered_place_reads_with_the_table_full() {
    let (bus, client, sent, servers) = lab_with(true, false).await;
    let low = client.low_level();
    low.add_device(N, &mac(2)).await.unwrap();
    fill(&bus, low).await;
    let update = watched(&client).await;
    assert!(update.value.is_some(), "{update:?}");
    assert_eq!(who_is(&sent), 0);
    settle().await;
    stop(servers).await;
}

/// The client, its sends, and a handle placed at an impostor.
type Placed = (
    Arc<Bus>,
    Client<TestTransport>,
    SendLog,
    Vec<BACnetServer<TestTransport>>,
    Device<TestTransport>,
);

/// The device at station 2 is quiet, an impostor at station 3 claims N, and
/// the table has `left` rows left. A handle is placed at station 3 on that
/// lone claim, provisionally for the resolve wait.
async fn placed_with_rows_left(left: usize) -> Placed {
    let (bus, client, sent, servers) = lab_with(true, true).await;
    bus.i_am(3, N);
    bus.silence(2);
    let low = client.low_level();
    fill(&bus, low).await;
    fill_reserve(&bus, low, left).await;
    let device = client.device(N).await.unwrap();
    assert_eq!(device.address(), at(3));
    (bus, client, sent, servers, device)
}

/// Another lookup's answer takes the table's last row.
async fn last_row_taken(bus: &Bus, client: &Client<TestTransport>) {
    let low = client.low_level();
    let other = DeviceInstanceRange::single(N + 1).unwrap();
    low.who_is(Broadcast::Local, Some(other)).await.unwrap();
    bus.i_am_from(3, Some((9, &[1])), N + 1);
    settle().await;
    assert_eq!(low.discovered_devices().await.len(), 5_120);
}

/// [`placed_with_rows_left`], and then the last row is taken; the client has
/// seen every change of the table's.
async fn placed_on_the_impostor() -> Placed {
    let (bus, client, sent, servers, device) = placed_with_rows_left(1).await;
    last_row_taken(&bus, &client).await;
    client.sweep();
    (bus, client, sent, servers, device)
}

/// Station 2 claims `instance`, which the table drops, with no event.
async fn claim_dropped(bus: &Bus, client: &Client<TestTransport>, instance: u32) {
    bus.i_am(2, instance);
    settle().await;
    let row = client.low_level().get_device_at(0, at(2).mac()).await;
    assert!(row.is_none());
}

/// The client judges its places at the table's next change, here station 3
/// announcing itself again.
async fn judged(bus: &Bus, client: &Client<TestTransport>) {
    bus.i_am(3, N);
    settle().await;
    client.sweep();
}

/// The claim of the device at station 2 comes a second late and is dropped
/// with no event (#2833). It contests the place as a claim the table took
/// would (#2824): a write asks again and writes nothing, and so does a new
/// handle; also once the window is over, whether or not the place was judged
/// in between, and though another claim was dropped after it. One dropped
/// for another instance contests nothing.
#[tokio::test(start_paused = true)]
async fn a_dropped_claim_contests_a_place_a_lone_claim_gave() {
    for next in [
        "write",
        "new handle",
        "write after the window",
        "judged after the window",
        "another drop after the window",
        "another's drop",
    ] {
        let (bus, client, sent, servers, device) = placed_on_the_impostor().await;
        let instance = if next == "another's drop" { N + 1 } else { N };
        claim_dropped(&bus, &client, instance).await;
        if next.ends_with("after the window") {
            past_provisional().await;
        }
        match next {
            "judged after the window" => judged(&bus, &client).await,
            "another drop after the window" => claim_dropped(&bus, &client, N).await,
            _ => {}
        }
        let refused = match next {
            "new handle" => client.device(N).await.map(drop),
            _ => device.write("ai:1 oos", "true", None).await.map(drop),
        };
        if next == "another's drop" {
            refused.unwrap();
            assert_eq!(writes(&sent), 1);
        } else {
            assert!(
                matches!(refused, Err(OpsError::TableFull { instance: N })),
                "{next}: {refused:?}"
            );
            assert_eq!(writes(&sent), 0, "{next}");
        }
        stop(servers).await;
    }
}

/// The claim is dropped while a write waits for its turn at the impostor
/// (#3268). It asks again, and with no row left for the device's answer that
/// says the table is full: nothing was sent.
#[tokio::test(start_paused = true)]
async fn a_claim_dropped_while_a_write_waits_holds_it_back() {
    let (bus, client, sent, servers, device) = placed_on_the_impostor().await;
    let looked = who_is(&sent);
    let write = async { device.write("ai:1 oos", "true", None).await.map(drop) };
    let busy = client.limits().turn(&at(3)).await.unwrap();
    let (wrote, ()) = tokio::join!(write, async {
        settle().await;
        claim_dropped(&bus, &client, N).await;
        assert_eq!(who_is(&sent), looked);
        drop(busy);
    });
    assert!(
        matches!(wrote, Err(OpsError::TableFull { instance: N })),
        "{wrote:?}"
    );
    assert_eq!((who_is(&sent), writes(&sent)), (looked + 1, 0));
    stop(servers).await;
}

/// So is one dropped while the low-level placement asks the impostor: with
/// no address to name, it says that the table is full.
#[tokio::test(start_paused = true)]
async fn a_claim_dropped_while_the_first_is_asked_places_nothing() {
    for dropped in [true, false] {
        let (bus, client, sent, servers, _) = placed_with_rows_left(1).await;
        let (low, limits) = (client.low_level(), client.limits());
        let asked = requests(&sent, READ, 3);
        let busy = limits.turn(&at(3)).await.unwrap();
        let place = place_instance(low, limits, N, None, look(), &|_| None);
        let (placement, ()) = tokio::join!(place, async {
            tokio::time::sleep(RESOLVE_WAIT).await;
            last_row_taken(&bus, &client).await;
            if dropped {
                claim_dropped(&bus, &client, N).await;
            }
            assert_eq!(requests(&sent, READ, 3), asked, "the question waits");
            drop(busy);
        });
        let placed = placement.unwrap().placed;
        if dropped {
            let full = matches!(placed, Err(OpsError::TableFull { instance: N }));
            assert!(full, "{placed:?}");
        } else {
            assert_eq!(placed.unwrap(), at(3));
        }
        stop(servers).await;
    }
}

/// The same in a write's second wait: the first claim, which had it ask
/// again, was another station's, which is silent, and there was a row left
/// then. The device's own claim is dropped, so no address of it could be
/// named, and the write ends as the table is full, nothing sent.
#[tokio::test(start_paused = true)]
async fn a_claim_dropped_before_a_writes_second_turn_ends_it() {
    for dropped in [true, false] {
        let (bus, client, sent, servers, device) = placed_with_rows_left(2).await;
        let write = async { device.write("ai:1 oos", "true", None).await.map(drop) };
        let busy = client.limits().turn(&at(3)).await.unwrap();
        let (wrote, ()) = tokio::join!(write, async {
            settle().await;
            bus.i_am(4, N);
            settle().await;
            drop(busy);
            let busy = client.limits().turn(&at(3)).await.unwrap();
            // Station 4's silence is over, and the new window still open.
            tokio::time::sleep(Duration::from_millis(2_500)).await;
            assert_eq!(requests(&sent, READ, 4), 1);
            last_row_taken(&bus, &client).await;
            if dropped {
                claim_dropped(&bus, &client, N).await;
            }
            drop(busy);
        });
        if dropped {
            let full = matches!(wrote, Err(OpsError::TableFull { instance: N }));
            assert!(full, "{wrote:?}");
        } else {
            wrote.unwrap();
        }
        assert_eq!(writes(&sent), usize::from(!dropped));
        stop(servers).await;
    }
}

/// A claim dropped only after the window contests nothing, as one the table
/// took then doesn't: a station that fills the table can't stop the writes
/// to a placed device by claiming its instance. The write goes out and a new
/// handle joins the place, nothing asked, whether or not the place was
/// judged between the window's end and the drop; and so again after the
/// next drop.
#[tokio::test(start_paused = true)]
async fn a_claim_dropped_after_the_window_contests_nothing() {
    for handle_first in [false, true] {
        for looked_at in [false, true] {
            let (bus, client, sent, servers, device) = placed_on_the_impostor().await;
            past_provisional().await;
            if looked_at {
                judged(&bus, &client).await;
            }
            let asked =
                |sent: &SendLog| who_is(sent) + requests(sent, READ, 2) + requests(sent, READ, 3);
            let before = asked(&sent);
            for round in 1..=2 {
                claim_dropped(&bus, &client, N).await;
                if handle_first {
                    let joined = client.device(N).await.unwrap();
                    assert_eq!(joined.address(), at(3));
                }
                device.write("ai:1 oos", "true", None).await.unwrap();
                let joined = client.device(N).await.unwrap();
                assert_eq!(joined.address(), at(3));
                assert_eq!(writes(&sent), round);
            }
            assert_eq!(asked(&sent), before, "nothing asked");
            stop(servers).await;
        }
    }
}

/// Nor does a claim dropped before the placement began, for an earlier
/// lookup: the device had this one's Who-Is to answer. The write goes out
/// and a new handle joins the place, nothing asked again.
#[tokio::test(start_paused = true)]
async fn a_claim_dropped_before_the_placement_contests_nothing() {
    let (bus, client, sent, servers) = lab_with(true, true).await;
    bus.i_am(3, N);
    bus.silence(2);
    let low = client.low_level();
    fill(&bus, low).await;
    let range = DeviceInstanceRange::single(N).unwrap();
    low.who_is(Broadcast::Local, Some(range)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(30)).await;
    claim_dropped(&bus, &client, N).await;

    let device = client.device(N).await.unwrap();
    assert_eq!(device.address(), at(3));
    assert_eq!((who_is(&sent), requests(&sent, READ, 3)), (2, 1));
    device.write("ai:1 oos", "true", None).await.unwrap();
    assert_eq!(client.device(N).await.unwrap().address(), at(3));
    assert_eq!(writes(&sent), 1);
    assert_eq!((who_is(&sent), requests(&sent, READ, 3)), (2, 1));
    stop(servers).await;
}

/// A scan that found less than answered it says so by the count (#3253):
/// the device's answer to it finds no room, and moves the count once.
#[tokio::test(start_paused = true)]
async fn a_scan_with_the_table_full_moves_the_count() {
    let (bus, client, _, servers) = lab_with(true, false).await;
    let found = client.discover(Discover::local()).await.unwrap();
    assert_eq!(found.len(), 1);
    client.low_level().clear_devices().await;
    fill(&bus, client.low_level()).await;
    let before = client.device_table_drops();
    let found = client.discover(Discover::local()).await.unwrap();
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(client.device_table_drops(), before + 1);
    assert_eq!(client.low_level().device_table_drops(), before + 1);
    stop(servers).await;
}
