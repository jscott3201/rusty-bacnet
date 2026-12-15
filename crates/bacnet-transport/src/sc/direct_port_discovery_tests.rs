//! Discovery on a link that dials direct through a BACnet/SC port's TLS
//! configuration (#2852): the port's initiate setting gates it, and a
//! dialer of the link's own given later forgets the port.

use super::*;

/// A link dialling direct through a port's configuration (#2852): while
/// the port's initiate setting is off, a unicast goes to the hub with no
/// Address-Resolution first; turned on, discovery asks again.
#[tokio::test]
async fn initiate_off_sends_through_the_hub_with_no_address_resolution() {
    use crate::sc_tls::direct_accept::direct_accept_tests::TestCa;
    let port = crate::sc_tls::ScPortTls::new(TestCa::generate().node());
    let both = crate::sc_tls::Functions {
        initiate: true,
        accept: false,
    };
    let initiate = |on| {
        let mut changes = bacnet_types::sc_port::ScPortChanges::default();
        changes.direct_initiate = Some(on);
        port.prepare(&changes, both).unwrap().swap().unwrap().run();
    };
    initiate(false);
    let (client, hub) = LoopbackWebSocket::pair();
    let mut transport = ScTransport::new(client, [1; 6])
        .with_device_uuid([1; 16])
        .with_connect_timeout_ms(200)
        .with_direct_port_tls(&port);
    let hub_task = tokio::spawn(async move {
        data_attribute_tests::hub_accept(&hub, [0x10; 6]).await;
        hub
    });
    let _rx = transport.start().await.unwrap();
    let hub = hub_task.await.unwrap();
    transport.send_unicast(NPDU, &TARGET).await.unwrap();
    let msg = decode_sc_message(&hub_recv(&hub).await).unwrap();
    assert_eq!(msg.function, ScFunction::EncapsulatedNpdu);
    assert_eq!(msg.destination_vmac, Some(TARGET));
    assert!(
        hub_try_recv(&hub).await.is_none(),
        "something more than the NPDU"
    );

    initiate(true);
    let (sent, asked) = tokio::join!(transport.send_unicast(NPDU, &TARGET), hub_recv(&hub));
    let msg = decode_sc_message(&asked).unwrap();
    assert_eq!(msg.function, ScFunction::AddressResolution);
    sent.unwrap();
    transport.stop().await.unwrap();
}

/// A dialer of the link's own given after the port's (#2852) forgets the
/// port: discovery no longer follows its initiate setting, and the port's
/// activations no longer retire this link's members.
#[test]
fn a_dialer_of_its_own_forgets_the_port() {
    use crate::sc_tls::direct_accept::direct_accept_tests::TestCa;
    let ca = TestCa::generate();
    let port = crate::sc_tls::ScPortTls::new(ca.node());
    let transport =
        ScTransport::new(LoopbackWebSocket::pair().0, [1; 6]).with_direct_port_tls(&port);
    assert!(port.binds_direct(&transport.direct_membership));
    let transport = transport.with_direct_tls(ca.node());
    assert!(!port.binds_direct(&transport.direct_membership));
    let mut off = bacnet_types::sc_port::ScPortChanges::default();
    off.direct_initiate = Some(false);
    port.prepare(&off, crate::sc_tls::Functions::default())
        .unwrap()
        .swap()
        .unwrap()
        .run();
    assert_eq!(transport.direct_initiates_for_test(), Some(true));

    let transport = transport.with_direct_port_tls(&port);
    assert!(port.binds_direct(&transport.direct_membership));
    let (attempted, peers) = (
        Arc::new(Mutex::new(Vec::new())),
        mpsc::unbounded_channel().0,
    );
    let transport = transport.with_custom_direct_dialer(fake_dialer(attempted, peers));
    assert!(!port.binds_direct(&transport.direct_membership));
}

/// The membership a hub link's port took when the transport was bound to
/// it (#2852) is given back with the binding: a dialer of the link's own,
/// or a second port for the direct dials, unbinds the first port, and the
/// same port given again keeps both.
#[test]
fn another_direct_dialer_unbinds_the_hub_s_port() {
    // What `bind_port_tls` does for a TLS transport's hub dials.
    fn bound_to(transport: &ScTransport<LoopbackWebSocket>, port: &crate::sc_tls::ScPortTls) {
        port.bind_direct(&transport.direct_membership);
        *transport.observer.port_tls.locked() = Some(port.clone());
    }
    use crate::sc_tls::direct_accept::direct_accept_tests::TestCa;
    let ca = TestCa::generate();
    let (hub, other) = (
        crate::sc_tls::ScPortTls::new(ca.node()),
        crate::sc_tls::ScPortTls::new(ca.node()),
    );
    let transport = ScTransport::new(LoopbackWebSocket::pair().0, [1; 6]);
    bound_to(&transport, &hub);
    let transport = transport.with_direct_tls(ca.node());
    assert!(!hub.binds_direct(&transport.direct_membership));
    assert!(transport.observer.port_tls.locked().is_none());

    bound_to(&transport, &hub);
    let transport = transport.with_direct_port_tls(&hub);
    assert!(hub.binds_direct(&transport.direct_membership));
    assert!(transport.observer.port_tls.locked().is_some());
    let transport = transport.with_direct_port_tls(&other);
    assert!(!hub.binds_direct(&transport.direct_membership));
    assert!(other.binds_direct(&transport.direct_membership));
    assert!(transport.observer.port_tls.locked().is_none());
}
