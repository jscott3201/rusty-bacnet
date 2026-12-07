//! The recorder alone: what each event leaves in a record, the bounds, and
//! the dates. The link's own path through them is in `port_status_tests`.
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use bacnet_types::enums::{ErrorClass, ErrorCode, ScConnectionState as RowState};
use bacnet_types::primitives::{Date, Time};
use bacnet_types::sc_port::{MAX_DIRECT_CONNECTIONS, MAX_ERROR_DETAILS, MAX_URI_OCTETS, ScHub};

use super::*;
use crate::sc::ScWebSocketErrorKind as Kind;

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

fn up(generation: u64, uri: Option<&str>, vmac: Vmac) -> DirectUp {
    DirectUp {
        generation,
        uri: uri.map(str::to_owned),
        vmac,
        uuid: [7; 16],
        address: Some("192.0.2.9:47808".parse().unwrap()),
    }
}

#[test]
fn a_recorder_that_saw_nothing_reads_as_never_connected() {
    let recorder = ScPortRecorder::new();
    for hub in [ScHub::Primary, ScHub::Failover] {
        assert_eq!(recorder.hub_connection(hub), BACnetSCHubConnection::NEVER);
    }
    assert!(recorder.direct_connections().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_hub_record_follows_connect_failure_and_both_kinds_of_end() {
    let recorder = ScPortRecorder::new();
    recorder.lend_clock(clock(9));
    recorder.hub_connected(ScActiveHub::Primary);
    let record = recorder.hub_connection(ScHub::Primary);
    assert_eq!(record.connection_state, RowState::CONNECTED);
    assert_eq!(hour(record.connect_timestamp), Some(9));
    assert_eq!(hour(record.disconnect_timestamp), None);
    assert_eq!((record.error, record.error_details), (None, None));

    // An end with a cause is an error, and keeps the connect time.
    recorder.hub_disconnected(ScActiveHub::Primary, &ScDisconnectCause::HeartbeatTimeout);
    let record = recorder.hub_connection(ScHub::Primary);
    assert_eq!(record.connection_state, RowState::DISCONNECTED_WITH_ERRORS);
    assert_eq!(
        record.error,
        Some((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT))
    );
    assert!(record.error_details.unwrap().contains("heartbeat"));
    assert_eq!(hour(record.connect_timestamp), Some(9));
    assert_eq!(hour(record.disconnect_timestamp), Some(9));

    // A failed attempt carries the code its NAK gave.
    let nak = ScDisconnectCause::Nak {
        result_for: crate::sc_frame::ScFunction::ConnectRequest,
        error_class: ErrorClass::COMMUNICATION,
        error_code: ErrorCode::NODE_DUPLICATE_VMAC,
    };
    recorder.hub_connect_failed(ScActiveHub::Primary, &nak);
    let record = recorder.hub_connection(ScHub::Primary);
    assert_eq!(record.connection_state, RowState::FAILED_TO_CONNECT);
    assert_eq!(
        record.error,
        Some((ErrorClass::COMMUNICATION, ErrorCode::NODE_DUPLICATE_VMAC))
    );

    // A connect clears the error; an end in order leaves none.
    recorder.hub_connected(ScActiveHub::Primary);
    assert_eq!(recorder.hub_connection(ScHub::Primary).error, None);
    for cause in [ScDisconnectCause::LocalClose, ScDisconnectCause::PeerClose] {
        recorder.hub_connected(ScActiveHub::Primary);
        recorder.hub_disconnected(ScActiveHub::Primary, &cause);
        let record = recorder.hub_connection(ScHub::Primary);
        assert_eq!(record.connection_state, RowState::NOT_CONNECTED);
        assert_eq!((record.error, record.error_details), (None, None));
    }
    // None of it touched the other hub.
    assert_eq!(
        recorder.hub_connection(ScHub::Failover),
        BACnetSCHubConnection::NEVER
    );
    recorder.reset();
    assert_eq!(
        recorder.hub_connection(ScHub::Primary),
        BACnetSCHubConnection::NEVER
    );
}

/// With no clock every date reads unspecified; a clock lent later dates
/// what happened before it from each event's age, and later events as they
/// happen.
#[tokio::test(start_paused = true)]
async fn events_before_a_clock_are_dated_from_their_age_when_one_is_lent() {
    let recorder = ScPortRecorder::new();
    recorder.hub_connected(ScActiveHub::Primary);
    tokio::time::advance(Duration::from_secs(3600)).await;
    recorder.hub_disconnected(ScActiveHub::Primary, &ScDisconnectCause::PeerClose);
    tokio::time::advance(Duration::from_secs(2 * 3600)).await;
    let record = recorder.hub_connection(ScHub::Primary);
    assert_eq!(record.connect_timestamp, UNSPECIFIED_DATE_TIME);
    assert_eq!(record.disconnect_timestamp, UNSPECIFIED_DATE_TIME);

    recorder.lend_clock(clock(12));
    let record = recorder.hub_connection(ScHub::Primary);
    assert_eq!(hour(record.connect_timestamp), Some(9));
    assert_eq!(hour(record.disconnect_timestamp), Some(10));
    // A stamp never set stays unspecified, and a dated one is not redated.
    assert_eq!(
        recorder.hub_connection(ScHub::Failover).connect_timestamp,
        UNSPECIFIED_DATE_TIME
    );
    recorder.lend_clock(clock(20));
    assert_eq!(
        hour(recorder.hub_connection(ScHub::Primary).connect_timestamp),
        Some(9)
    );
    recorder.hub_connected(ScActiveHub::Failover);
    assert_eq!(
        hour(recorder.hub_connection(ScHub::Failover).connect_timestamp),
        Some(20)
    );
}

/// A clock with no date to give leaves the stamp unspecified for good.
#[tokio::test(start_paused = true)]
async fn a_clock_with_no_date_leaves_the_stamp_unspecified() {
    let recorder = ScPortRecorder::new();
    recorder.lend_clock(Box::new(|_| None));
    recorder.hub_connected(ScActiveHub::Primary);
    recorder.lend_clock(clock(9));
    assert_eq!(
        recorder.hub_connection(ScHub::Primary).connect_timestamp,
        UNSPECIFIED_DATE_TIME
    );
}

/// The clock is asked once for an event, not once for each read.
#[tokio::test(start_paused = true)]
async fn an_event_is_dated_once() {
    let asked = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&asked);
    let inner = clock(9);
    let recorder = ScPortRecorder::new();
    recorder.lend_clock(Box::new(move |age| {
        counter.fetch_add(1, Ordering::SeqCst);
        inner(age)
    }));
    recorder.hub_connected(ScActiveHub::Primary);
    for _ in 0..5 {
        recorder.hub_connection(ScHub::Primary);
        recorder.direct_connections();
    }
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_direct_record_follows_a_dial_from_failure_to_its_end() {
    let recorder = ScPortRecorder::new();
    recorder.lend_clock(clock(9));
    let peer = [0x22; 6];
    let refused = ScDisconnectCause::WebSocket(Kind::TcpRefused);
    recorder.direct_dial_failed(peer, "wss://peer.example/sc", &refused);
    let rows = recorder.direct_connections();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].uri, "wss://peer.example/sc");
    assert_eq!(rows[0].connection_state, RowState::FAILED_TO_CONNECT);
    assert!(rows[0].error.is_some());
    // The peer never confirmed who it is.
    assert_eq!((rows[0].peer_vmac, rows[0].peer_uuid), (None, None));
    assert_eq!(rows[0].peer_address, None);

    // The dial that works takes the failed one's place.
    recorder.direct_established(up(4, Some("wss://peer.example/sc"), peer));
    let rows = recorder.direct_connections();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].connection_state, RowState::CONNECTED);
    assert_eq!(rows[0].error, None);
    assert_eq!(rows[0].peer_vmac, Some(peer));
    assert_eq!(rows[0].peer_uuid, Some([7; 16]));
    assert!(rows[0].peer_address.is_some());
    // A second dial that fails while it is up leaves its record alone.
    recorder.direct_dial_failed(peer, "wss://other.example/sc", &refused);
    assert_eq!(recorder.direct_connections(), rows);

    // The first end is the one kept, and another generation's is not its.
    recorder.direct_ended(5, None);
    assert_eq!(
        recorder.direct_connections()[0].connection_state,
        RowState::CONNECTED
    );
    recorder.direct_ended(4, Some(&ScDisconnectCause::HeartbeatTimeout));
    recorder.direct_ended(4, None);
    let rows = recorder.direct_connections();
    assert_eq!(rows[0].connection_state, RowState::DISCONNECTED_WITH_ERRORS);
    assert_eq!(
        rows[0].error,
        Some((ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT))
    );
    assert_eq!(hour(rows[0].disconnect_timestamp), Some(9));
}

/// An accepted connection has no URI, and is its own record beside one
/// this node dialled to the same peer.
#[tokio::test(start_paused = true)]
async fn an_accepted_connection_has_an_empty_uri_and_its_own_record() {
    let recorder = ScPortRecorder::new();
    let peer = [0x22; 6];
    recorder.direct_established(up(1, Some("wss://peer.example/sc"), peer));
    recorder.direct_established(up(2, None, peer));
    let rows = recorder.direct_connections();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].uri, "");
    assert_eq!(rows[1].peer_vmac, Some(peer));
    recorder.direct_ended(2, None);
    let rows = recorder.direct_connections();
    assert_eq!(rows[0].connection_state, RowState::CONNECTED);
    assert_eq!(rows[1].connection_state, RowState::NOT_CONNECTED);
    assert_eq!(rows[1].error, None);
}

/// A URI that doesn't fit a row is kept empty and counted, whichever way it
/// fails; one at the limit is kept.
#[tokio::test(start_paused = true)]
async fn a_uri_that_does_not_fit_a_row_is_kept_empty() {
    let recorder = ScPortRecorder::new();
    let at_limit = format!("wss://{}", "a".repeat(MAX_URI_OCTETS - 6));
    let over = format!("{at_limit}a");
    let refused = ScDisconnectCause::WebSocket(Kind::TcpRefused);
    recorder.direct_dial_failed([1; 6], &at_limit, &refused);
    recorder.direct_dial_failed([2; 6], &over, &refused);
    recorder.direct_dial_failed([3; 6], "wss://peer.example/\u{7}sc", &refused);
    recorder.direct_established(up(9, Some(&over), [4; 6]));
    let rows = recorder.direct_connections();
    let uris: Vec<&str> = rows.iter().map(|row| row.uri.as_str()).collect();
    assert_eq!(uris, [at_limit.as_str(), "", "", ""]);
    assert_eq!(recorder.blanked_uris(), 3);
}

/// A flood of failed dials to new peers, each with a URI of a megabyte,
/// leaves the list at its cap and holds none of the text.
#[tokio::test(start_paused = true)]
async fn a_flood_of_dials_leaves_the_list_at_its_cap() {
    let recorder = ScPortRecorder::new();
    let huge = "w".repeat(1 << 20);
    let refused = ScDisconnectCause::Other("x".repeat(1 << 20));
    for n in 0..10_000u32 {
        let [a, b, c, d] = n.to_be_bytes();
        recorder.direct_dial_failed([0x02, 0, a, b, c, d], &huge, &refused);
    }
    let rows = recorder.direct_connections();
    assert_eq!(rows.len(), MAX_DIRECT_CONNECTIONS);
    let held: usize = (rows.iter())
        .map(|row| row.uri.len() + row.error_details.as_ref().map_or(0, String::len))
        .sum();
    assert!(held <= MAX_DIRECT_CONNECTIONS * MAX_ERROR_DETAILS, "{held}");
    assert_eq!(recorder.blanked_uris(), 10_000);
    // The newest are the ones kept.
    assert_eq!(
        recorder.records.locked().direct[0].peer,
        [0x02, 0, 0, 0, 0x26, 0xF0]
    );
}

/// Room for a new record comes from the oldest that has ended; connected
/// ones go only when every record is connected.
#[tokio::test(start_paused = true)]
async fn a_full_list_gives_up_ended_records_before_connected_ones() {
    let recorder = ScPortRecorder::new();
    let cap = u8::try_from(MAX_DIRECT_CONNECTIONS).unwrap();
    for n in 0..cap {
        recorder.direct_established(up(u64::from(n), None, [n; 6]));
    }
    recorder.direct_ended(5, None);
    recorder.direct_established(up(100, None, [100; 6]));
    let peers = |recorder: &ScPortRecorder| -> Vec<Vmac> {
        (recorder.direct_connections().iter())
            .filter_map(|row| row.peer_vmac)
            .collect()
    };
    let held = peers(&recorder);
    assert_eq!(held.len(), MAX_DIRECT_CONNECTIONS);
    assert!(!held.contains(&[5; 6]) && held.contains(&[0; 6]));
    // All connected now: the oldest goes.
    recorder.direct_established(up(101, None, [101; 6]));
    let held = peers(&recorder);
    assert_eq!(held.len(), MAX_DIRECT_CONNECTIONS);
    assert!(!held.contains(&[0; 6]) && held.contains(&[101; 6]));
}

/// The details are this node's words: short, printable, and never the text
/// of a cause that may hold a peer's.
#[test]
fn details_are_short_printable_and_never_a_peers_text() {
    let peers = "PEER-TEXT\u{1b}[31m".repeat(100);
    let causes = [
        ScDisconnectCause::Other(peers),
        ScDisconnectCause::WebSocketClosed { close_status: 1011 },
        ScDisconnectCause::UpgradeRefused { http_status: 503 },
        ScDisconnectCause::WebSocket(Kind::DirectSubprotocolMissing),
        ScDisconnectCause::DialTimeout { stage: None },
        ScDisconnectCause::MalformedResult,
    ];
    for cause in causes {
        let ((class, _), text) = unexplained(&cause);
        assert_eq!(class, ErrorClass::COMMUNICATION);
        assert!(
            !text.is_empty() && text.len() <= MAX_ERROR_DETAILS,
            "{text}"
        );
        assert!(text.chars().all(|c| c.is_ascii_graphic() || c == ' '));
        assert!(!text.contains("PEER-TEXT"));
    }
    assert_eq!(fault(&ScDisconnectCause::LocalClose), None);
    assert_eq!(fault(&ScDisconnectCause::PeerClose), None);
    assert_eq!(
        unexplained(&ScDisconnectCause::Other(String::new())).0.1,
        ErrorCode::OTHER
    );
}
