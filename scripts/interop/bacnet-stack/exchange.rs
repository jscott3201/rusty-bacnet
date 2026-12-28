//! What an exchange with the peer must look like, datagram by datagram.
//!
//! The values alone don't show a missing acknowledgement: the peer waits for
//! its timer, sends again, and the read ends well five seconds late (#3256).
//! So each function here walks the datagrams the relay noted, in their order,
//! and says what is wrong with the first one that shouldn't be there.
//!
//! The walk over a message in segments, with the acknowledgement that is
//! owed at each point, follows `trace.py` of the check against BACnet4J by
//! Andrew Rodgers, ACE IoT Solutions (README.md here, "Credit").

use bacnet_encoding::apdu::{Apdu, SegmentAck, decode_apdu};
use bacnet_encoding::npdu::decode_npdu;
use bacnet_transport::bvll::{BvlcFunction, decode_bvll};
use bacnet_types::enums::ConfirmedServiceChoice;
use bytes::Bytes;

/// Which end sent a datagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Our client or node.
    Ours,
    /// The C stack's server.
    Peer,
}

/// A datagram as the relay passed it on.
#[derive(Debug, Clone)]
pub struct Datagram {
    /// Who sent it.
    pub from: End,
    /// All of its octets, from the BVLL header on.
    pub octets: Bytes,
}

impl Datagram {
    /// The APDU, and how many octets it has. Both ends are on one network
    /// and address each other, so nothing else belongs on the wire.
    fn apdu(&self) -> Result<(Apdu, usize), String> {
        let wrong = |error: &dyn std::fmt::Display| format!("{:?} sent {error}", self.from);
        let message = decode_bvll(&self.octets).map_err(|error| wrong(&error))?;
        let npdu = match message.npdu() {
            Some(npdu) if message.function == BvlcFunction::ORIGINAL_UNICAST_NPDU => npdu,
            _ => return Err(wrong(&format!("a {:?}", message.function))),
        };
        let npdu = decode_npdu(npdu).map_err(|error| wrong(&error))?;
        if npdu.is_network_message() || npdu.source.is_some() || npdu.destination.is_some() {
            return Err(wrong(&"a network message or a routed one"));
        }
        let octets = npdu.payload.len();
        let apdu = decode_apdu(npdu.payload).map_err(|error| wrong(&error))?;
        Ok((apdu, octets))
    }
}

/// One message, sent in segments: which came, and which acknowledgement is
/// due before the next may come.
#[derive(Default)]
struct Segments {
    /// How many came.
    count: usize,
    /// The window its first segment proposed.
    proposed: u8,
    /// The window the last acknowledgement stated.
    window: u8,
    /// Segments since the last acknowledgement.
    since: u8,
    /// The segment that waits for its acknowledgement.
    owed: Option<u8>,
    /// Whether the last segment came.
    whole: bool,
    /// The acknowledged segment numbers.
    acknowledged: Vec<u8>,
}

impl Segments {
    /// A segment came. The first, the last of each window and the final one
    /// are each acknowledged before anything else comes (Clause 5.4).
    fn segment(&mut self, number: u8, proposed: u8, more: bool) -> Result<(), String> {
        match self.owed {
            Some(owed) if owed == number => {
                return Err(format!("segment {number} came again, not yet acknowledged"));
            }
            Some(owed) => {
                return Err(format!(
                    "segment {number} came before segment {owed} was acknowledged"
                ));
            }
            None => {}
        }
        if self.whole || usize::from(number) != self.count {
            return Err(format!(
                "segment {number} came after {} segments",
                self.count
            ));
        }
        if self.count == 0 {
            self.proposed = proposed;
        }
        self.count += 1;
        self.since += 1;
        self.whole = !more;
        if self.count == 1 || self.whole || self.since == self.window {
            self.owed = Some(number);
        }
        Ok(())
    }

    fn acknowledge(&mut self, ack: &SegmentAck) -> Result<(), String> {
        let (number, window) = (ack.sequence_number, ack.actual_window_size);
        if ack.negative_ack || self.owed != Some(number) {
            let kind = if ack.negative_ack { "negative " } else { "" };
            return Err(format!(
                "a {kind}acknowledgement of segment {number} came, due was {:?}",
                self.owed
            ));
        }
        if window == 0 || window > self.proposed {
            return Err(format!(
                "segment {number} was acknowledged with window {window}, proposed was {}",
                self.proposed
            ));
        }
        self.owed = None;
        self.window = window;
        self.since = 0;
        self.acknowledged.push(number);
        Ok(())
    }

    fn done(&self) -> bool {
        self.whole && self.owed.is_none()
    }
}

/// A read whose answer came in segments, as the wire showed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentedRead {
    /// Segments of the request; 0 when it went in one piece.
    pub request_segments: usize,
    /// Segments of the answer.
    pub answer_segments: usize,
    /// The window the peer proposed for its answer.
    pub proposed_window: u8,
    /// The answer's segments our end acknowledged.
    pub acknowledged: Vec<u8>,
}

/// Check that `datagrams` are one request of `service` that states
/// `max_apdu`, and its answer in segments: nothing twice, nothing else
/// between, and every acknowledgement in its place. The peer must propose a
/// window above one, or the check would prove nothing about #3256.
pub fn segmented_read(
    datagrams: &[Datagram],
    service: ConfirmedServiceChoice,
    max_apdu: u16,
) -> Result<SegmentedRead, String> {
    let (mut request, mut answer) = (Segments::default(), Segments::default());
    let mut invoke_id = None;
    for datagram in datagrams {
        let (apdu, octets) = datagram.apdu()?;
        let (id, of) = match &apdu {
            Apdu::ConfirmedRequest(sent) => (sent.invoke_id, sent.service_choice),
            Apdu::ComplexAck(sent) => (sent.invoke_id, sent.service_choice),
            Apdu::SegmentAck(sent) => (sent.invoke_id, service),
            other => return Err(format!("{:?} sent {other:?}", datagram.from)),
        };
        if of != service || *invoke_id.get_or_insert(id) != id {
            return Err(format!("another exchange came between: {of:?}, id {id}"));
        }
        match (datagram.from, &apdu) {
            (End::Ours, Apdu::ConfirmedRequest(sent)) => {
                if sent.max_apdu_length != max_apdu || !sent.segmented_response_accepted {
                    return Err(format!(
                        "the request states a maximum APDU of {} and segments accepted {}",
                        sent.max_apdu_length, sent.segmented_response_accepted
                    ));
                }
                if sent.segmented {
                    request
                        .segment(
                            sent.sequence_number.unwrap_or_default(),
                            sent.proposed_window_size.unwrap_or_default(),
                            sent.more_follows,
                        )
                        .map_err(|error| format!("request: {error}"))?;
                } else if std::mem::replace(&mut request.whole, true) {
                    return Err("the request went out again".into());
                }
            }
            (End::Peer, Apdu::SegmentAck(ack)) if ack.sent_by_server => {
                request
                    .acknowledge(ack)
                    .map_err(|error| format!("request: {error}"))?;
            }
            (End::Peer, Apdu::ComplexAck(sent)) => {
                if !request.done() {
                    return Err("the answer came before the request was whole".into());
                }
                if !sent.segmented || octets > usize::from(max_apdu) {
                    return Err(format!(
                        "an answer of {octets} octets came, segmented {}",
                        sent.segmented
                    ));
                }
                answer
                    .segment(
                        sent.sequence_number.unwrap_or_default(),
                        sent.proposed_window_size.unwrap_or_default(),
                        sent.more_follows,
                    )
                    .map_err(|error| format!("answer: {error}"))?;
            }
            (End::Ours, Apdu::SegmentAck(ack)) if !ack.sent_by_server => {
                answer
                    .acknowledge(ack)
                    .map_err(|error| format!("answer: {error}"))?;
            }
            (from, other) => return Err(format!("{from:?} sent {other:?}")),
        }
    }
    if !answer.done() {
        return Err(format!(
            "the exchange stops after {} segments of the answer, with an acknowledgement due for \
             {:?}",
            answer.count, answer.owed
        ));
    }
    if answer.count < 2 || answer.proposed < 2 {
        return Err(format!(
            "{} segments with a proposed window of {} prove nothing here",
            answer.count, answer.proposed
        ));
    }
    Ok(SegmentedRead {
        request_segments: request.count,
        answer_segments: answer.count,
        proposed_window: answer.proposed,
        acknowledged: answer.acknowledged,
    })
}

/// Check that our end acknowledged each of `expected` confirmed COV
/// notifications, once and before the peer sent the next or the same again,
/// and that the datagrams hold nothing else but our own requests of
/// `requests` and their acknowledgements.
pub fn acknowledged_notifications(
    datagrams: &[Datagram],
    expected: usize,
    requests: &[ConfirmedServiceChoice],
) -> Result<(), String> {
    let notification = ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION;
    let (mut count, mut owed, mut asked) = (0, None, None);
    for datagram in datagrams {
        match (datagram.from, datagram.apdu()?.0) {
            (End::Peer, Apdu::ConfirmedRequest(sent)) if sent.service_choice == notification => {
                match owed.replace(sent.invoke_id) {
                    None => {}
                    Some(owed) if owed == sent.invoke_id => {
                        return Err(format!(
                            "notification {owed} came again, not yet acknowledged"
                        ));
                    }
                    Some(owed) => {
                        return Err(format!(
                            "notification {} came before notification {owed} was acknowledged",
                            sent.invoke_id
                        ));
                    }
                }
            }
            (End::Ours, Apdu::SimpleAck(ack)) if ack.service_choice == notification => {
                if owed.take() != Some(ack.invoke_id) {
                    return Err(format!("notification {} wasn't due", ack.invoke_id));
                }
                count += 1;
            }
            (End::Ours, Apdu::ConfirmedRequest(sent))
                if asked.is_none() && requests.contains(&sent.service_choice) =>
            {
                asked = Some((sent.invoke_id, sent.service_choice));
            }
            (End::Peer, Apdu::SimpleAck(ack))
                if asked == Some((ack.invoke_id, ack.service_choice)) =>
            {
                asked = None;
            }
            (from, other) => return Err(format!("{from:?} sent {other:?}")),
        }
    }
    if let Some(owed) = owed {
        return Err(format!("notification {owed} was not acknowledged"));
    }
    if count != expected || asked.is_some() {
        return Err(format!(
            "{count} of {expected} notifications were acknowledged, waiting for {asked:?}"
        ));
    }
    Ok(())
}
