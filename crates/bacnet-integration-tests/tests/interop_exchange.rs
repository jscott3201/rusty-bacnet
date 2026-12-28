//! The wire check of the manual interoperability probe (#3263), over
//! datagrams made here: it must fail for a missing acknowledgement, since
//! the values the probe reads don't show one.
#![forbid(unsafe_code)]

#[path = "../../../scripts/interop/bacnet-stack/exchange.rs"]
mod exchange;

use bacnet_encoding::apdu::{
    Apdu, ComplexAck, ConfirmedRequest, SegmentAck, SimpleAck, encode_apdu,
};
use bacnet_encoding::npdu::{Npdu, encode_npdu};
use bacnet_transport::bvll::{Bvll, encode_bvll};
use bacnet_types::enums::ConfirmedServiceChoice;
use bytes::{Bytes, BytesMut};
use exchange::{Datagram, End, acknowledged_notifications, segmented_read};

const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;
const NOTIFY: ConfirmedServiceChoice = ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION;
const SUBSCRIBE: ConfirmedServiceChoice = ConfirmedServiceChoice::SUBSCRIBE_COV;

fn datagram(from: End, apdu: &Apdu) -> Datagram {
    let (mut payload, mut npdu, mut octets) = (BytesMut::new(), BytesMut::new(), BytesMut::new());
    encode_apdu(&mut payload, apdu).unwrap();
    let message = Npdu {
        payload: payload.freeze(),
        ..Npdu::default()
    };
    encode_npdu(&mut npdu, &message).unwrap();
    encode_bvll(&mut octets, &Bvll::OriginalUnicastNpdu(&npdu)).unwrap();
    Datagram {
        from,
        octets: octets.freeze(),
    }
}

fn request(from: End, invoke_id: u8, service_choice: ConfirmedServiceChoice) -> Datagram {
    let request = ConfirmedRequest {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: true,
        max_segments: None,
        max_apdu_length: 480,
        invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice,
        service_request: Bytes::from_static(&[0]),
    };
    datagram(from, &Apdu::ConfirmedRequest(request))
}

fn simple_ack(from: End, invoke_id: u8, service_choice: ConfirmedServiceChoice) -> Datagram {
    let ack = SimpleAck {
        invoke_id,
        service_choice,
    };
    datagram(from, &Apdu::SimpleAck(ack))
}

/// Segment `number` of an answer of five, with a proposed window.
fn segment(number: u8, window: u8) -> Datagram {
    let answer = ComplexAck {
        segmented: true,
        more_follows: number < 4,
        invoke_id: 1,
        sequence_number: Some(number),
        proposed_window_size: Some(window),
        service_choice: READ,
        service_ack: Bytes::from_static(&[0]),
    };
    datagram(End::Peer, &Apdu::ComplexAck(answer))
}

/// Our acknowledgement of segment `number`, and the window from there on.
fn ack(number: u8, window: u8) -> Datagram {
    let ack = SegmentAck {
        negative_ack: false,
        sent_by_server: false,
        invoke_id: 1,
        sequence_number: number,
        actual_window_size: window,
    };
    datagram(End::Ours, &Apdu::SegmentAck(ack))
}

/// A request and the datagrams of its answer, as the check judges them.
fn read(answer: impl IntoIterator<Item = Datagram>) -> Result<exchange::SegmentedRead, String> {
    let mut datagrams = vec![request(End::Ours, 1, READ)];
    datagrams.extend(answer);
    segmented_read(&datagrams, READ, 480)
}

#[test]
fn a_read_with_every_acknowledgement_in_its_place_passes() {
    let whole = [
        segment(0, 32),
        ack(0, 3),
        segment(1, 32),
        segment(2, 32),
        segment(3, 32),
        ack(3, 3),
        segment(4, 32),
        ack(4, 3),
    ];
    let seen = read(whole.clone()).unwrap();
    assert_eq!(seen.request_segments, 0);
    assert_eq!(seen.answer_segments, 5);
    assert_eq!(seen.proposed_window, 32);
    assert_eq!(seen.acknowledged, [0, 3, 4]);

    // Any one of its datagrams left out is a fault.
    for missing in 0..whole.len() {
        let mut rest = whole.to_vec();
        rest.remove(missing);
        read(rest).unwrap_err();
    }
}

#[test]
fn a_first_segment_that_waits_for_its_acknowledgement_fails() {
    // What #3256 looked like: the peer's timer passes, and it sends again.
    let late = read([segment(0, 32), segment(0, 32), ack(0, 3)]).unwrap_err();
    assert!(late.contains("segment 0 came again"), "{late}");
    let missing = read([segment(0, 32), segment(1, 32)]).unwrap_err();
    assert!(missing.contains("before segment 0"), "{missing}");
}

#[test]
fn a_peer_that_proposes_a_window_of_one_proves_nothing() {
    let answer = (0..5).flat_map(|number| [segment(number, 1), ack(number, 1)]);
    let refused = read(answer).unwrap_err();
    assert!(refused.contains("prove nothing"), "{refused}");
}

#[test]
fn each_notification_is_acknowledged_once_before_the_next() {
    let judge = |datagrams: &[Datagram]| acknowledged_notifications(datagrams, 2, &[SUBSCRIBE]);
    let whole = [
        request(End::Ours, 9, SUBSCRIBE),
        simple_ack(End::Peer, 9, SUBSCRIBE),
        request(End::Peer, 1, NOTIFY),
        simple_ack(End::Ours, 1, NOTIFY),
        request(End::Peer, 2, NOTIFY),
        simple_ack(End::Ours, 2, NOTIFY),
    ];
    judge(&whole).unwrap();
    for missing in 0..whole.len() {
        let mut rest = whole.to_vec();
        rest.remove(missing);
        judge(&rest).unwrap_err();
    }
    let again = [
        request(End::Peer, 1, NOTIFY),
        request(End::Peer, 1, NOTIFY),
        simple_ack(End::Ours, 1, NOTIFY),
    ];
    let again = judge(&again).unwrap_err();
    assert!(again.contains("notification 1 came again"), "{again}");
}
