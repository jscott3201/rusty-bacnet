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
    let both = crate::sc_tls::BuiltWith {
        initiate: true,
        ..Default::default()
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
    port.prepare(&off, crate::sc_tls::BuiltWith::default())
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

/// Each hub socket or dial of the link's own, and a listener of another
/// configuration, gives the hub's port back with the membership it took
/// (#2852), through the one helper every hub unbind goes through; with the
/// direct dials still through that port, the membership stays.
#[tokio::test]
async fn a_hub_socket_of_its_own_gives_the_hub_s_port_back() {
    use crate::sc_tls::direct_accept::direct_accept_tests::TestCa;
    use crate::sc_tls::{DirectAcceptConfig, ScPortTls};
    // What `bind_port_tls` does for a TLS transport's hub dials.
    fn bound(port: &ScPortTls) -> ScTransport<LoopbackWebSocket> {
        let transport =
            ScTransport::new(LoopbackWebSocket::pair().0, [1; 6]).with_device_uuid([1; 16]);
        port.bind_direct(&transport.direct_membership);
        *transport.observer.port_tls.locked() = Some(port.clone());
        transport
    }
    let ca = TestCa::generate();
    let hub = ScPortTls::new(ca.node());
    let given_back = |transport: &ScTransport<LoopbackWebSocket>, how: &str| {
        assert!(transport.observer.port_tls.locked().is_none(), "{how}");
        assert!(!hub.binds_direct(&transport.direct_membership), "{how}");
    };

    given_back(
        &bound(&hub).with_failover(LoopbackWebSocket::pair().0),
        "a failover socket",
    );
    given_back(&bound(&hub).with_connector(dial), "a connector");
    given_back(
        &bound(&hub).with_failover_connector(dial),
        "a failover connector",
    );

    let other = ScPortTls::new(ca.node());
    let accept =
        DirectAcceptConfig::for_port("127.0.0.1:0".parse().unwrap(), [1; 6], [1; 16], &other);
    let (transport, mut listener) = bound(&hub).with_direct_listener(accept).await.unwrap();
    given_back(&transport, "a listener of another configuration");
    assert!(other.binds_direct(&transport.direct_membership));
    listener.stop().await;

    // Direct dials through the hub's port still retire under it.
    let transport = bound(&hub).with_direct_port_tls(&hub).with_connector(dial);
    assert!(transport.observer.port_tls.locked().is_none());
    assert!(hub.binds_direct(&transport.direct_membership));
}

/// A hub socket of the link's own, as `with_connector` takes it.
fn dial() -> impl Future<Output = Result<LoopbackWebSocket, Error>> + Send {
    std::future::ready(Ok(LoopbackWebSocket::pair().0))
}

/// A listener accepting through the hub's port keeps the link's members
/// under it (#2852): after a hub socket or dial of the link's own, or a
/// direct dialer of another configuration, the port's next activation
/// still retires a member the listener accepted under it.
#[tokio::test]
async fn a_listener_through_the_hub_s_port_keeps_its_members_under_it() {
    use crate::sc::direct_membership::{Claim, DirectRole};
    use crate::sc_tls::direct_accept::direct_accept_tests::TestCa;
    use crate::sc_tls::{BuiltWith, DirectAcceptConfig, ScPortTls};
    type Link = ScTransport<LoopbackWebSocket>;
    type Change = fn(Link, &TestCa) -> Link;
    let ca = TestCa::generate();
    let changes: [(&str, Change); 4] = [
        ("a failover socket", |link, _| {
            link.with_failover(LoopbackWebSocket::pair().0)
        }),
        ("a connector", |link, _| link.with_connector(dial)),
        ("a failover connector", |link, _| {
            link.with_failover_connector(dial)
        }),
        ("a direct dialer of another configuration", |link, ca| {
            link.with_direct_tls(ca.node())
        }),
    ];
    for (how, change) in changes {
        let port = ScPortTls::new(ca.node());
        // Hub dials bound to the port, as `bind_port_tls` binds them.
        let link = ScTransport::new(LoopbackWebSocket::pair().0, [1; 6]).with_device_uuid([1; 16]);
        port.bind_direct(&link.direct_membership);
        *link.observer.port_tls.locked() = Some(port.clone());
        let address = "127.0.0.1:0".parse().unwrap();
        let accept = DirectAcceptConfig::for_port(address, [1; 6], [1; 16], &port);
        let (link, mut listener) = link.with_direct_listener(accept).await.unwrap();
        let link = change(link, &ca);
        assert!(link.observer.port_tls.locked().is_none(), "{how}");
        assert!(port.binds_direct(&link.direct_membership), "{how}");

        // A member accepted under the port; the port then turns accept off.
        let (_, trust) = port.for_direct(DirectRole::Accepted).unwrap();
        let claim = Claim::unverified([0x43; 16], [0x02, 0, 0, 0, 0, 0x43]);
        let reserved =
            link.direct_membership
                .reserve(claim, [1; 16], [1; 6], DirectRole::Accepted, 4);
        let member = reserved.unwrap().under(Some(trust)).commit();
        assert!(member.is_current(), "{how}");
        let mut off = bacnet_types::sc_port::ScPortChanges::default();
        off.direct_accept = Some(false);
        let both = BuiltWith {
            initiate: true,
            accept: true,
            ..Default::default()
        };
        port.prepare(&off, both).unwrap().swap().unwrap().run();
        assert!(
            !member.is_current(),
            "{how}: the activation left the member"
        );
        listener.stop().await;
    }
}

/// A link whose direct dials and listener go through one port, its dials
/// then moved to another port (#2852): the first keeps the members its
/// listener accepts, and an activation of its retires them; discovery and
/// the dials follow the second alone.
#[tokio::test]
async fn dials_moved_to_another_port_leave_the_listener_s_members_under_the_first() {
    use crate::sc::direct_membership::{Claim, DirectRole};
    use crate::sc_tls::direct_accept::direct_accept_tests::TestCa;
    use crate::sc_tls::{BuiltWith, DirectAcceptConfig, ScPortTls};
    let ca = TestCa::generate();
    let (first, second) = (ScPortTls::new(ca.node()), ScPortTls::new(ca.node()));
    let off = |port: &ScPortTls, role: DirectRole| {
        let mut changes = bacnet_types::sc_port::ScPortChanges::default();
        match role {
            DirectRole::Outbound => changes.direct_initiate = Some(false),
            DirectRole::Accepted => changes.direct_accept = Some(false),
        }
        let both = BuiltWith {
            initiate: true,
            accept: true,
            ..Default::default()
        };
        port.prepare(&changes, both).unwrap().swap().unwrap().run();
    };
    let link = ScTransport::new(LoopbackWebSocket::pair().0, [1; 6])
        .with_device_uuid([1; 16])
        .with_direct_port_tls(&first);
    let address = "127.0.0.1:0".parse().unwrap();
    let accept = DirectAcceptConfig::for_port(address, [1; 6], [1; 16], &first);
    let (link, mut listener) = link.with_direct_listener(accept).await.unwrap();
    let link = link.with_direct_port_tls(&second);
    assert!(first.binds_direct(&link.direct_membership), "its listener");
    assert!(second.binds_direct(&link.direct_membership), "its dials");

    let (_, trust) = first.for_direct(DirectRole::Accepted).unwrap();
    let claim = Claim::unverified([0x43; 16], [0x02, 0, 0, 0, 0, 0x43]);
    let reserved =
        (link.direct_membership).reserve(claim, [1; 16], [1; 6], DirectRole::Accepted, 4);
    let member = reserved.unwrap().under(Some(trust)).commit();
    off(&first, DirectRole::Outbound);
    assert_eq!(link.direct_initiates_for_test(), Some(true));
    assert!(member.is_current(), "only initiate was turned off");
    off(&second, DirectRole::Outbound);
    assert_eq!(link.direct_initiates_for_test(), Some(false));
    off(&first, DirectRole::Accepted);
    assert!(!member.is_current(), "the first port's activation left it");
    listener.stop().await;
}
