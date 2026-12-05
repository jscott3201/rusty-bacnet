//! `router_message_decode`: every network-message payload view of
//! `bacnet_router_core::message`, given the same octets as a payload.
//!
//! - Each fixed-length view (Who-Is-Router, I-Could-Be-Router,
//!   Establish-Connection, Disconnect-Connection, Network-Number-Is) accepts
//!   exactly the lengths its layout gives, with the fields at their
//!   offsets, and refuses any other length with `DataError::Length` naming
//!   the payload's length; Network-Number-Is writes its data back as it
//!   came.
//! - A network list ([`Networks`]) accepts an even length only, lists the
//!   pairs in order, and writes back the same octets, refusing a buffer one
//!   octet short without writing to it.
//! - A routing table ([`RoutingEntries`]) is read exactly as [`entries`],
//!   a walk of the count and the entries written from the layout without the
//!   crate's code: the same verdict, count and entries, and the entries
//!   laid end to end are the input. With no Port Info in any entry, the
//!   writer gives the input back.
//!
//! libFuzzer stands in for the rest: no panic or overflow (the target
//! builds with debug assertions), no allocation past its limit.

use bacnet_router_core::message::{
    DataError, DisconnectConnection, EstablishConnection, ICouldBeRouter, NetworkNumberIs,
    Networks, RoutingEntries, WhoIsRouter,
};

/// Runs every check on `input`.
pub fn check(input: &[u8]) {
    fixed_lengths(input);
    networks(input);
    routing_entries(input);
}

/// The refusal a view gives `input` for its length.
fn bad_length(input: &[u8]) -> DataError {
    DataError::Length {
        length: input.len(),
    }
}

/// The views of one fixed layout each.
fn fixed_lengths(input: &[u8]) {
    let network = |at: usize| u16::from_be_bytes([input[at], input[at + 1]]);
    match WhoIsRouter::parse(input) {
        Ok(WhoIsRouter::All) => assert!(input.is_empty()),
        Ok(WhoIsRouter::Network(asked)) => {
            assert_eq!(input.len(), 2);
            assert_eq!(asked, network(0));
        }
        Err(error) => {
            assert!(!input.is_empty() && input.len() != 2);
            assert_eq!(error, bad_length(input));
        }
    }
    let three = input.len() == 3;
    match ICouldBeRouter::parse(input) {
        Ok(offer) => {
            assert!(three);
            assert_eq!(
                (offer.network, offer.performance_index),
                (network(0), input[2])
            );
        }
        Err(error) => assert!(!three && error == bad_length(input)),
    }
    match EstablishConnection::parse(input) {
        Ok(request) => {
            assert!(three);
            assert_eq!(
                (request.network, request.termination_time),
                (network(0), input[2])
            );
        }
        Err(error) => assert!(!three && error == bad_length(input)),
    }
    match NetworkNumberIs::parse(input) {
        Ok(number) => {
            assert!(three);
            assert_eq!((number.network, number.flag), (network(0), input[2]));
            assert_eq!(number.to_bytes().as_slice(), input);
            assert_eq!(
                number.is_configured(),
                input[2] == NetworkNumberIs::CONFIGURED
            );
        }
        Err(error) => assert!(!three && error == bad_length(input)),
    }
    match DisconnectConnection::parse(input) {
        Ok(request) => {
            assert_eq!(input.len(), 2);
            assert_eq!(request.network, network(0));
        }
        Err(error) => assert!(input.len() != 2 && error == bad_length(input)),
    }
}

/// A list of two-octet network numbers.
fn networks(input: &[u8]) {
    let list = match Networks::parse(input) {
        Ok(list) => list,
        Err(error) => {
            assert!(!input.len().is_multiple_of(2), "an even list refused");
            assert_eq!(error, bad_length(input));
            return;
        }
    };
    assert!(input.len().is_multiple_of(2), "an odd list accepted");
    assert_eq!(list.len(), input.len() / 2);
    assert_eq!(list.is_empty(), input.is_empty());
    assert_eq!(list.as_bytes(), input);
    let listed: Vec<u16> = list.iter().collect();
    let expected: Vec<u16> = (0..input.len() / 2)
        .map(|index| u16::from_be_bytes([input[2 * index], input[2 * index + 1]]))
        .collect();
    assert_eq!(listed, expected);
    if let Some(&first) = expected.first() {
        assert!(list.contains(first));
    }

    let mut wire = vec![0u8; input.len()];
    assert_eq!(
        Networks::write(listed.iter().copied(), &mut wire),
        Ok(input.len())
    );
    assert_eq!(wire, input);
    if let Some(short) = input.len().checked_sub(1) {
        let mut wire = vec![0xA5u8; short];
        assert_eq!(
            Networks::write(listed.iter().copied(), &mut wire),
            Err(DataError::NoRoom {
                needed: input.len(),
                available: short
            })
        );
        assert!(
            wire.iter().all(|&octet| octet == 0xA5),
            "a refused write wrote"
        );
    }
}

/// One entry of a routing table: network, Port ID and Port Info.
type Entry<'a> = (u16, u8, &'a [u8]);

/// The count and entries of a routing table, read from the layout: a count
/// octet, then that many entries of a network, a Port ID, an info length
/// and that much Port Info, ending exactly at the input's end.
pub fn entries(input: &[u8]) -> Option<(u8, Vec<Entry<'_>>)> {
    let (&count, mut rest) = input.split_first()?;
    let mut entries = Vec::new();
    for _ in 0..count {
        if rest.len() < 4 {
            return None;
        }
        let network = u16::from_be_bytes([rest[0], rest[1]]);
        let (port_id, info_len) = (rest[2], usize::from(rest[3]));
        let info = rest.get(4..4 + info_len)?;
        entries.push((network, port_id, info));
        rest = &rest[4 + info_len..];
    }
    rest.is_empty().then_some((count, entries))
}

/// An Initialize-Routing-Table's, or its Ack's, data.
fn routing_entries(input: &[u8]) {
    let expected = entries(input);
    let table = match RoutingEntries::parse(input) {
        Ok(table) => table,
        Err(error) => {
            assert!(expected.is_none(), "a valid table refused: {expected:?}");
            assert_eq!(error, bad_length(input));
            return;
        }
    };
    let (count, expected) = expected.expect("an invalid table accepted");
    assert_eq!(table.count(), count);
    let read: Vec<Entry<'_>> = table
        .iter()
        .map(|entry| (entry.network, entry.port_id, entry.port_info))
        .collect();
    assert_eq!(read, expected);

    let mut laid_out = vec![count];
    for (network, port_id, info) in &read {
        laid_out.extend_from_slice(&network.to_be_bytes());
        laid_out.push(*port_id);
        laid_out.push(u8::try_from(info.len()).expect("Port Info of at most 255 octets"));
        laid_out.extend_from_slice(info);
    }
    assert_eq!(laid_out, input);

    if read.iter().all(|(_, _, info)| info.is_empty()) {
        let pairs = read.iter().map(|&(network, port_id, _)| (network, port_id));
        let mut wire = vec![0u8; input.len()];
        assert_eq!(RoutingEntries::write(pairs, &mut wire), Ok(input.len()));
        assert_eq!(wire, input);
    }
}
