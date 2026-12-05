//! The local delivery of an NPDU whose reply can't be addressed: one no
//! received frame gives, as the decoder refuses its addresses first, so
//! these build the NPDU by hand (#2916).
use super::*;

/// An arrival on port 0, network 1, from link source `source`.
fn arrival(source: &[u8]) -> Arrival<'_> {
    Arrival {
        port: PortId(0),
        network: 1,
        source,
        source_mac: Mac::from_slice(source).unwrap(),
        link_group: false,
        now: Instant::ZERO,
    }
}

/// SNET and SADR the decoder refuses: SNET 0xFFFF, an empty SADR and one
/// past `MAX_MAC_LEN`.
fn unaddressable() -> [Address<'static>; 3] {
    const LONG: [u8; crate::MAX_MAC_LEN + 1] = [7; crate::MAX_MAC_LEN + 1];
    [
        Address {
            network: GLOBAL_NETWORK,
            mac: &[7],
        },
        Address {
            network: 5,
            mac: &[],
        },
        Address {
            network: 5,
            mac: &LONG,
        },
    ]
}

/// A reply that can't be addressed makes no delivery, where it once
/// panicked, and the receive path reports it as unwritable.
#[test]
fn a_reply_that_cant_be_addressed_is_no_delivery() {
    let at = arrival(&[9]);
    for source in unaddressable() {
        let npdu = Npdu {
            source: Some(source),
            ..Npdu::apdu(&[0x10, 0x08])
        };
        assert_eq!(local(&at, &npdu, true, false), None, "{source:?}");
    }
    assert_eq!(delivery(None), Received::Discarded(Discard::Unwritable));

    let npdu = Npdu::apdu(&[0x10, 0x08]);
    let delivered = delivery(local(&at, &npdu, true, false));
    assert!(matches!(delivered, Received::Local(local) if local.reply.peer() == [9]));
}

/// The router counts each one as a write failure.
#[test]
fn an_unaddressable_delivery_counts_as_a_write_failure() {
    let mut storage: Storage<1, 8, 0, 1> = Storage::new();
    let at = arrival(&[9]);
    for (count, source) in (1..).zip(unaddressable()) {
        let npdu = Npdu {
            source: Some(source),
            ..Npdu::apdu(&[0x10, 0x08])
        };
        assert_eq!(storage.deliver(&at, &npdu, false, false), None);
        assert_eq!(storage.counters.write_failures, count);
    }
}
