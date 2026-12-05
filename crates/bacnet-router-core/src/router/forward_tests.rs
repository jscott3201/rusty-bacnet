//! A forwarding rewrite the writer refuses. No received frame gives one: a
//! port's network is never 0, and the SADR the rewrite carries is the
//! frame's own, which the decoder bounds, or the link source, which
//! admission bounds to 1 to 18 octets (#2851). So this builds the arrival
//! by hand, from an empty link source, whose SADR no NPDU may carry.
use super::*;
use crate::npdu::NpduLimits;
use crate::router::{Action, Groups, Options, Permissive, PortConfig, Router};
use crate::{Instant, Mac, PortId};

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

/// A port on `network` with the one-octet MAC `mac`.
fn port(network: u16, mac: u8) -> PortConfig {
    PortConfig::new(
        network,
        Mac::from_slice(&[mac]).unwrap(),
        NpduLimits::both(501),
        Groups::None,
    )
}

#[test]
fn an_unwritable_forward_is_dropped_and_counted() {
    let mut storage: Storage<2, 256, 0, 1> = Storage::new();
    let ports = [port(1, 1), port(2, 2)];
    let mut engine = Router::new(&mut storage, &ports, Options::HOSTED, Instant::ZERO).unwrap();
    let npdu = Npdu {
        destination: Some(Address {
            network: 2,
            mac: &[5],
        }),
        hop_count: 255,
        ..Npdu::apdu(&[0x10, 0x08])
    };
    let route = Route::direct(PortId(1));

    let store = engine.store();
    assert_eq!(
        store.forward(&arrival(&[]), &npdu, &route, &mut Permissive),
        Received::Discarded(Discard::Unwritable)
    );
    assert_eq!(store.counters.write_failures, 1);

    // From a one-octet source the same NPDU goes out, that source its SADR.
    assert_eq!(
        store.forward(&arrival(&[9]), &npdu, &route, &mut Permissive),
        Received::Handled
    );
    let Action::Send(send) = engine.poll_action() else {
        panic!("the forward");
    };
    assert_eq!(send.port, PortId(1));
    let sent = Npdu::decode(send.npdu).unwrap();
    assert_eq!(
        sent.source,
        Some(Address {
            network: 1,
            mac: &[9],
        })
    );
    assert_eq!(engine.counters().write_failures, 1);
}
