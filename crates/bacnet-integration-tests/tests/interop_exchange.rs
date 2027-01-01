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
use exchange::{Datagram, End, SegmentedRead, acknowledged_notifications, segmented_read};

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

/// A request in one piece; tests change what they need of it.
fn whole_request(invoke_id: u8, service_choice: ConfirmedServiceChoice) -> ConfirmedRequest {
    ConfirmedRequest {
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
    }
}

fn request(from: End, invoke_id: u8, service_choice: ConfirmedServiceChoice) -> Datagram {
    let request = whole_request(invoke_id, service_choice);
    datagram(from, &Apdu::ConfirmedRequest(request))
}

/// Segment `number` of our request of four, with a proposed window of 8.
fn part(number: u8) -> Datagram {
    let part = ConfirmedRequest {
        segmented: true,
        more_follows: number < 3,
        sequence_number: Some(number),
        proposed_window_size: Some(8),
        ..whole_request(1, READ)
    };
    datagram(End::Ours, &Apdu::ConfirmedRequest(part))
}

fn simple_ack(from: End, invoke_id: u8, service_choice: ConfirmedServiceChoice) -> Datagram {
    let ack = SimpleAck {
        invoke_id,
        service_choice,
    };
    datagram(from, &Apdu::SimpleAck(ack))
}

/// Segment `number` of an answer, with a proposed window.
fn segment_of(number: u8, more_follows: bool, window: u8, octets: usize) -> Datagram {
    let answer = ComplexAck {
        segmented: true,
        more_follows,
        invoke_id: 1,
        sequence_number: Some(number),
        proposed_window_size: Some(window),
        service_choice: READ,
        service_ack: vec![0; octets].into(),
    };
    datagram(End::Peer, &Apdu::ComplexAck(answer))
}

/// Segment `number` of an answer of five.
fn segment(number: u8, window: u8) -> Datagram {
    segment_of(number, number < 4, window, 1)
}

/// The acknowledgement of segment `number` by `from`, and the window from
/// there on.
fn ack_by(from: End, number: u8, window: u8) -> Datagram {
    let ack = SegmentAck {
        negative_ack: false,
        sent_by_server: from == End::Peer,
        invoke_id: 1,
        sequence_number: number,
        actual_window_size: window,
    };
    datagram(from, &Apdu::SegmentAck(ack))
}

/// Our acknowledgement of a segment of the answer.
fn ack(number: u8, window: u8) -> Datagram {
    ack_by(End::Ours, number, window)
}

/// The peer's acknowledgement of a segment of our request, with a window of 2.
fn taken(number: u8) -> Datagram {
    ack_by(End::Peer, number, 2)
}

/// An answer in five segments, acknowledged with a window of three.
fn answer() -> Vec<Datagram> {
    vec![
        segment(0, 32),
        ack(0, 3),
        segment(1, 32),
        segment(2, 32),
        segment(3, 32),
        ack(3, 3),
        segment(4, 32),
        ack(4, 3),
    ]
}

/// A request in four segments, acknowledged with a window of two.
fn request_in_segments() -> Vec<Datagram> {
    vec![
        part(0),
        taken(0),
        part(1),
        part(2),
        taken(2),
        part(3),
        taken(3),
    ]
}

fn judge(datagrams: &[Datagram]) -> Result<SegmentedRead, String> {
    segmented_read(datagrams, READ, 480)
}

/// A request in one piece and the datagrams of its answer.
fn read(answer: impl IntoIterator<Item = Datagram>) -> Result<SegmentedRead, String> {
    let mut datagrams = vec![request(End::Ours, 1, READ)];
    datagrams.extend(answer);
    judge(&datagrams)
}

/// `datagrams` without the one at `missing`.
fn without(datagrams: &[Datagram], missing: usize) -> Vec<Datagram> {
    let mut rest = datagrams.to_vec();
    rest.remove(missing);
    rest
}

#[test]
fn a_read_with_every_acknowledgement_in_its_place_passes() {
    let seen = read(answer()).unwrap();
    assert_eq!(seen.request_segments, 0);
    assert_eq!(seen.answer_segments, 5);
    assert_eq!(seen.proposed_window, 32);
    assert_eq!(seen.acknowledged, [0, 3, 4]);

    // Any one of its datagrams left out is a fault, the request too.
    judge(&answer()).unwrap_err();
    for missing in 0..answer().len() {
        read(without(&answer(), missing)).unwrap_err();
    }
}

#[test]
fn a_request_in_segments_is_held_to_the_same() {
    let sent = request_in_segments();
    let whole = |request: Vec<Datagram>| judge(&[request, answer()].concat());
    let seen = whole(sent.clone()).unwrap();
    assert_eq!(seen.request_segments, 4);
    assert_eq!(seen.acknowledged, [0, 3, 4]);

    for missing in 0..sent.len() {
        let wrong = whole(without(&sent, missing)).unwrap_err();
        // The last acknowledgement is what the answer waits for.
        let expected = if missing + 1 < sent.len() {
            "request: "
        } else {
            "the answer came before the request was whole"
        };
        assert!(wrong.starts_with(expected), "{missing}: {wrong}");
    }
}

#[test]
fn an_answer_before_the_request_is_whole_fails() {
    for upto in 0..request_in_segments().len() {
        let mut early = request_in_segments();
        early.truncate(upto);
        early.push(segment(0, 32));
        let early = judge(&early).unwrap_err();
        assert!(early.contains("before the request was whole"), "{early}");
    }
}

#[test]
fn a_request_sent_again_or_with_other_limits_fails() {
    let again = [request(End::Ours, 1, READ), request(End::Ours, 1, READ)];
    let again = judge(&again).unwrap_err();
    assert!(again.contains("went out again"), "{again}");
    let again = judge(&[part(0), part(0)]).unwrap_err();
    assert!(again.contains("segment 0 came again"), "{again}");

    let limits = |max_apdu_length, segmented_response_accepted| {
        let request = ConfirmedRequest {
            max_apdu_length,
            segmented_response_accepted,
            ..whole_request(1, READ)
        };
        let request = datagram(End::Ours, &Apdu::ConfirmedRequest(request));
        judge(&[vec![request], answer()].concat())
    };
    limits(480, true).unwrap();
    for wrong in [limits(1476, true), limits(480, false)] {
        let wrong = wrong.unwrap_err();
        assert!(wrong.contains("the request states"), "{wrong}");
    }
}

#[test]
fn an_acknowledgement_counts_for_the_segments_of_the_other_end_only() {
    // One of our own for our request, and one of the peer for its answer.
    judge(&[part(0), ack(0, 2)]).unwrap_err();
    read([segment(0, 32), taken(0)]).unwrap_err();
    // Each end's own, but marked as sent by the other.
    let ack = SegmentAck {
        negative_ack: false,
        sent_by_server: true,
        invoke_id: 1,
        sequence_number: 0,
        actual_window_size: 3,
    };
    let ours = datagram(End::Ours, &Apdu::SegmentAck(ack.clone()));
    let wrong = read([segment(0, 32), ours]).unwrap_err();
    assert!(wrong.starts_with("Ours sent"), "{wrong}");
    let theirs = SegmentAck {
        sent_by_server: false,
        ..ack
    };
    let theirs = datagram(End::Peer, &Apdu::SegmentAck(theirs));
    let wrong = judge(&[part(0), theirs]).unwrap_err();
    assert!(wrong.starts_with("Peer sent"), "{wrong}");
}

#[test]
fn a_negative_acknowledgement_fails() {
    let negative = SegmentAck {
        negative_ack: true,
        sent_by_server: false,
        invoke_id: 1,
        sequence_number: 0,
        actual_window_size: 3,
    };
    let negative = datagram(End::Ours, &Apdu::SegmentAck(negative));
    let wrong = read([segment(0, 32), negative]).unwrap_err();
    assert!(wrong.contains("a negative acknowledgement"), "{wrong}");
}

#[test]
fn a_datagram_of_another_exchange_fails() {
    let service = ConfirmedServiceChoice::WRITE_PROPERTY;
    for (other, expected) in [
        (request(End::Ours, 2, READ), "another exchange"),
        (request(End::Ours, 1, service), "another exchange"),
        (simple_ack(End::Peer, 1, READ), "Peer sent"),
    ] {
        let wrong = judge(&[vec![other], answer()].concat()).unwrap_err();
        assert!(wrong.starts_with(expected), "{wrong}");
    }
}

#[test]
fn an_acknowledgement_with_a_window_above_the_proposed_fails() {
    let wrong = read([segment(0, 32), ack(0, 33)]).unwrap_err();
    assert!(wrong.contains("proposed was 32"), "{wrong}");
}

#[test]
fn an_answer_whole_or_too_long_fails() {
    let whole = ComplexAck {
        segmented: false,
        more_follows: false,
        invoke_id: 1,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: READ,
        service_ack: Bytes::from_static(&[0]),
    };
    let whole = datagram(End::Peer, &Apdu::ComplexAck(whole));
    let wrong = read([whole]).unwrap_err();
    assert!(wrong.contains("segmented false"), "{wrong}");
    // The header of a segment has five octets.
    let wrong = read([segment_of(0, true, 32, 476)]).unwrap_err();
    assert!(wrong.contains("481 octets"), "{wrong}");
}

#[test]
fn segment_numbers_begin_again_after_255() {
    let long = (0..300u16).flat_map(|at| {
        let number = (at % 256) as u8;
        let mut sent = vec![segment_of(number, at < 299, 2, 1)];
        // The first, every second one after it, and the last.
        if at % 2 == 0 || at == 299 {
            sent.push(ack(number, 2));
        }
        sent
    });
    assert_eq!(read(long).unwrap().answer_segments, 300);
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
fn a_window_of_one_or_a_single_segment_proves_nothing() {
    let answer = (0..5).flat_map(|number| [segment(number, 1), ack(number, 1)]);
    let refused = read(answer).unwrap_err();
    assert!(refused.contains("prove nothing"), "{refused}");
    let refused = read([segment_of(0, false, 32, 1), ack(0, 32)]).unwrap_err();
    assert!(refused.contains("prove nothing"), "{refused}");
}

#[test]
fn each_notification_is_acknowledged_once_before_the_next() {
    let judged = |datagrams: &[Datagram]| acknowledged_notifications(datagrams, 2, &[SUBSCRIBE]);
    let whole = [
        request(End::Ours, 9, SUBSCRIBE),
        simple_ack(End::Peer, 9, SUBSCRIBE),
        request(End::Peer, 1, NOTIFY),
        simple_ack(End::Ours, 1, NOTIFY),
        request(End::Peer, 2, NOTIFY),
        simple_ack(End::Ours, 2, NOTIFY),
    ];
    judged(&whole).unwrap();
    for missing in 0..whole.len() {
        judged(&without(&whole, missing)).unwrap_err();
    }
    let again = [
        request(End::Peer, 1, NOTIFY),
        request(End::Peer, 1, NOTIFY),
        simple_ack(End::Ours, 1, NOTIFY),
    ];
    let again = judged(&again).unwrap_err();
    assert!(again.contains("notification 1 came again"), "{again}");
    // One acknowledgement too many, after everything else.
    let twice = [whole.to_vec(), vec![simple_ack(End::Ours, 2, NOTIFY)]].concat();
    let twice = judged(&twice).unwrap_err();
    assert!(twice.contains("notification 2 wasn't due"), "{twice}");
}
