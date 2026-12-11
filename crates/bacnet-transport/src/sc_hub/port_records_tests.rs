//! The hub's port recorder alone: what a registration and its end leave,
//! the bounds, and the dates. The hub's own path through it is in
//! `port_records_live_tests`.
use std::time::Duration;

use bacnet_types::constructed::UNSPECIFIED_DATE_TIME;
use bacnet_types::primitives::{Date, Time};

use super::*;

fn recorder(max_clients: usize) -> Arc<HubPortRecorder> {
    let recorder = Arc::new(HubPortRecorder::default());
    recorder.holds_up_to(max_clients);
    recorder
}

fn address(host: u8) -> SocketAddr {
    SocketAddr::from(([192, 0, 2, host], 47808))
}

/// Register the client `id`: VMAC and UUID of that octet.
fn register(recorder: &Arc<HubPortRecorder>, id: u8) -> ConnectionRecord {
    recorder.connected(address(id), [id; 6], [id; 16])
}

/// A clock whose time of day is `hour` less the age asked for, in hours.
fn clock(hour: u8) -> ScPortClock {
    Box::new(move |age: Duration| {
        let hours = u8::try_from(age.as_secs() / 3600).ok()?;
        Some((
            Date {
                year: 126,
                month: 12,
                day: 7,
                day_of_week: 1,
            },
            Time {
                hour: hour.checked_sub(hours)?,
                minute: 0,
                second: 0,
                hundredths: 0,
            },
        ))
    })
}

fn hour(stamp: (Date, Time)) -> Option<u8> {
    (stamp != UNSPECIFIED_DATE_TIME).then_some(stamp.1.hour)
}

/// Every record's VMAC octet and state, in list order.
fn states(recorder: &HubPortRecorder) -> Vec<(u8, RowState)> {
    (recorder.connections().iter())
        .map(|record| (record.peer_vmac[0], record.connection_state))
        .collect()
}

/// A registration reads CONNECTED with what the node claimed; dropping its
/// token ends it in order, and a token told of a fault ends it with that
/// error. Each end moves the record to the back.
#[tokio::test(start_paused = true)]
async fn a_record_follows_its_registration() {
    let recorder = recorder(4);
    recorder.lend_clock(clock(9));
    let first = register(&recorder, 1);
    let mut second = register(&recorder, 2);
    let up = &recorder.connections()[0];
    assert_eq!(up.connection_state, RowState::CONNECTED);
    assert_eq!(
        up.peer_address,
        BACnetHostNPort::from_socket_addr(address(1))
    );
    assert_eq!((up.peer_vmac, up.peer_uuid), ([1; 6], [1; 16]));
    assert_eq!(hour(up.connect_timestamp), Some(9));
    assert_eq!(up.disconnect_timestamp, UNSPECIFIED_DATE_TIME);
    assert_eq!((up.error, &up.error_details), (None, &None));

    drop(first);
    assert_eq!(
        states(&recorder),
        [(2, RowState::CONNECTED), (1, RowState::NOT_CONNECTED)]
    );
    let ended = &recorder.connections()[1];
    assert_eq!(hour(ended.disconnect_timestamp), Some(9));
    assert_eq!(ended.error, None);

    second.fail(HEARTBEAT_TIMEOUT);
    drop(second);
    let failed = &recorder.connections()[1];
    assert_eq!(failed.peer_vmac, [2; 6]);
    assert_eq!(failed.connection_state, RowState::DISCONNECTED_WITH_ERRORS);
    assert_eq!(
        failed.error,
        Some((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT))
    );
    assert_eq!(
        failed.error_details.as_deref(),
        Some("no Heartbeat-ACK in time")
    );
}

/// A device that connects again takes its earlier record's place, under
/// whatever VMAC it uses now; the end of the earlier registration, coming
/// late, changes nothing.
#[test]
fn a_device_has_one_record() {
    let recorder = recorder(4);
    let earlier = recorder.connected(address(1), [1; 6], [7; 16]);
    let other = register(&recorder, 2);
    let later = recorder.connected(address(3), [3; 6], [7; 16]);
    assert_eq!(
        states(&recorder),
        [(2, RowState::CONNECTED), (3, RowState::CONNECTED)]
    );
    drop(earlier);
    assert_eq!(
        states(&recorder),
        [(2, RowState::CONNECTED), (3, RowState::CONNECTED)]
    );
    drop((other, later));
}

/// The list holds a record for each client the hub may hold and a fixed
/// few that ended. Past that a new connection gives up the record that
/// ended longest ago, and never one that is up.
#[test]
fn the_list_is_bounded_and_keeps_what_is_up() {
    let recorder = recorder(2);
    let capacity = 2 + ENDED_RECORDS_KEPT;
    let live = (register(&recorder, 200), register(&recorder, 201));
    // A churn of devices that connect and leave.
    for id in 0..150u8 {
        drop(register(&recorder, id));
        assert!(recorder.connections().len() <= capacity);
    }
    let held = states(&recorder);
    assert_eq!(held.len(), capacity);
    for id in [200, 201] {
        assert!(held.contains(&(id, RowState::CONNECTED)), "{held:?}");
    }
    // Of those that ended, the latest sixteen, the earliest first.
    let ended: Vec<u8> = (held.iter())
        .filter(|(_, state)| *state == RowState::NOT_CONNECTED)
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(ended, (134..150).collect::<Vec<u8>>());
    drop(live);
}

fn device(id: u32) -> DeviceUuid {
    let mut uuid = [0; 16];
    uuid[..4].copy_from_slice(&id.to_be_bytes());
    uuid
}

/// However many clients a hub is configured for, a churn of devices that
/// connect and leave keeps no more records than a port serves.
#[test]
fn a_churn_never_makes_the_list_longer_than_a_port_serves() {
    let recorder = recorder(usize::MAX);
    assert_eq!(recorder.capacity(), MAX_HUB_FUNCTION_CONNECTIONS_SERVED);
    for id in 0..=(MAX_HUB_FUNCTION_CONNECTIONS_SERVED as u32 + 50) {
        drop(recorder.connected(address(1), [1; 6], device(id)));
    }
    assert_eq!(
        recorder.connections().len(),
        MAX_HUB_FUNCTION_CONNECTIONS_SERVED
    );
}

/// A hub configured for more clients than a port serves, with that many
/// connected: every one has a record, so the list is as long as they are
/// many, never longer than `max_clients`, and keeps none that ended until
/// the live ones leave room below what a port serves.
#[test]
fn more_live_clients_than_a_port_serves_each_have_a_record_and_no_ended_one_is_kept() {
    const MAX: usize = 1500;
    let most = MAX_HUB_FUNCTION_CONNECTIONS_SERVED;
    let recorder = recorder(MAX);
    let ended = |recorder: &HubPortRecorder| {
        let list = recorder.connections();
        let up = |r: &&BACnetSCHubFunctionConnection| r.connection_state == RowState::CONNECTED;
        (list.len(), list.len() - list.iter().filter(up).count())
    };
    // A few come and go first: their ended records are in the list.
    for id in 0..10 {
        drop(recorder.connected(address(1), [1; 6], device(10_000 + id)));
    }
    assert_eq!(ended(&recorder), (10, 10));
    let mut live: Vec<_> = (0..MAX as u32)
        .map(|id| {
            let token = recorder.connected(address(1), [1; 6], device(id));
            assert!(recorder.connections().len() <= MAX);
            token
        })
        .collect();
    assert_eq!(ended(&recorder), (MAX, 0), "the ended ten made way");
    // The first of the list are the longest connected: what a port serves.
    assert_eq!(recorder.connections()[0].peer_uuid, device(0));

    // Above what a port serves, an end leaves no record.
    for _ in 0..(MAX - most) {
        live.pop();
    }
    assert_eq!(ended(&recorder), (most, 0));
    // Below it, the room is kept for the latest that ended.
    for _ in 0..40 {
        live.pop();
    }
    assert_eq!(ended(&recorder), (most, 40));
    // A new connection takes the place of the one that ended longest ago.
    live.push(recorder.connected(address(1), [1; 6], device(20_000)));
    assert_eq!(ended(&recorder), (most, 39));
}

/// A stop ends every record that is up in one pass, in order and in
/// place; the tokens dropped after it change nothing, a fault told to one
/// included, and the list is cut to its target. A client registered after
/// it is recorded and ended as any other.
#[tokio::test(start_paused = true)]
async fn ending_all_at_once_leaves_the_tokens_nothing_to_do() {
    let recorder = recorder(1500);
    recorder.lend_clock(clock(9));
    let gone = register(&recorder, 250);
    drop(gone);
    let mut live: Vec<_> = (0..1200)
        .map(|id| recorder.connected(address(1), [1; 6], device(id)))
        .collect();
    recorder.end_all();
    let list = recorder.connections();
    assert_eq!(list.len(), MAX_HUB_FUNCTION_CONNECTIONS_SERVED);
    assert!(
        list.iter()
            .all(|record| record.connection_state == RowState::NOT_CONNECTED
                && hour(record.disconnect_timestamp) == Some(9)
                && record.error.is_none())
    );
    // The earliest registrations went; the order of the rest stands.
    assert_eq!(list[0].peer_uuid, device(1200 - 1024));
    live[1199].fail(HEARTBEAT_TIMEOUT);
    drop(live);
    assert_eq!(recorder.connections(), list);

    let later = register(&recorder, 251);
    let last = recorder.connections().pop().unwrap();
    assert_eq!(last.connection_state, RowState::CONNECTED);
    drop(later);
    let last = recorder.connections().pop().unwrap();
    assert_eq!(
        (last.peer_vmac, last.connection_state),
        ([251; 6], RowState::NOT_CONNECTED)
    );
}

/// With no clock every time reads unspecified; a clock lent later dates
/// each event from its age, the refused requests too, and events after it
/// are dated as they happen.
#[tokio::test(start_paused = true)]
async fn a_clock_lent_later_dates_what_came_before() {
    let recorder = recorder(4);
    let first = register(&recorder, 1);
    recorder.request_failed(address(9), None, RequestFailure::TLS_TIMEOUT);
    tokio::time::advance(Duration::from_secs(3600)).await;
    drop(first);
    assert_eq!(
        recorder.connections()[0].connect_timestamp,
        UNSPECIFIED_DATE_TIME
    );
    assert_eq!(
        recorder.failed_requests()[0].timestamp,
        UNSPECIFIED_DATE_TIME
    );
    tokio::time::advance(Duration::from_secs(3600)).await;
    recorder.lend_clock(clock(12));
    let record = &recorder.connections()[0];
    assert_eq!(hour(record.connect_timestamp), Some(10));
    assert_eq!(hour(record.disconnect_timestamp), Some(11));
    assert_eq!(hour(recorder.failed_requests()[0].timestamp), Some(10));
    recorder.request_failed(address(8), None, RequestFailure::CONNECT_TIMEOUT);
    assert_eq!(hour(recorder.failed_requests()[1].timestamp), Some(12));
}

/// The hub reads as running from the start of its accept loop to its end.
#[test]
fn enabled_follows_the_accept_loop() {
    let recorder = recorder(4);
    assert!(!recorder.enabled());
    let running = recorder.running();
    assert!(recorder.enabled());
    drop(running);
    assert!(!recorder.enabled());
}
