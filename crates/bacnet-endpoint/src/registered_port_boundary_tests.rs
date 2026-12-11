use super::*;
use crate::{Node, read_only_server};
use bacnet_transport::bip::BipMode;
use bacnet_transport::link::{BipLink, Prebuilt};

#[tokio::test]
async fn registered_port_invalid_selection_profile_and_identity_fail_before_publication() {
    for selected in [
        oid(ObjectType::NETWORK_PORT, 0),
        oid(ObjectType::NETWORK_PORT, 256),
        oid(ObjectType::NETWORK_PORT, 3),
        device(),
    ] {
        let id = identity();
        let mut endpoint = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST))
            .device(id.clone())
            .database(id.build_database().unwrap())
            .registered_network_port(selected)
            .server(read_only_server())
            .build()
            .await
            .unwrap();
        assert!(endpoint.start().await.is_err());
        assert!(endpoint.bip_local_address().is_none());
        // The port step fails after the identity binding; the failed
        // preflight releases it (#2227), so without the identity's Device
        // object the database names no Device.
        let database = endpoint.database.as_ref().unwrap();
        database.write().await.remove(&device()).unwrap();
        assert_eq!(database.read().await.local_device().identifier(), None);
    }
    // BBMD and foreign-device links register in their own mode (#939); a
    // foreign device the transport refuses to start, a wildcard interface
    // and an identity mismatch are refused.
    for mode in 1..4 {
        let id = if mode == 2 {
            crate::DeviceIdentity::new(785, 555)
                .unwrap()
                .with_bip_port(2, 17, Ipv4Addr::UNSPECIFIED, 0)
                .unwrap()
        } else {
            identity()
        };
        let interface = if mode == 2 {
            Ipv4Addr::UNSPECIFIED
        } else {
            Ipv4Addr::LOCALHOST
        };
        let db = id.build_database().unwrap();
        let mut link = BipLink::new(interface, 0, Ipv4Addr::BROADCAST);
        if mode == 1 {
            link = link.mode(BipMode::Foreign(
                bacnet_transport::bip::ForeignDeviceConfig {
                    bbmd: (Ipv4Addr::LOCALHOST, 47808).into(),
                    renewal_interval: None,
                    ttl: 0,
                },
            ));
        }
        let id = if mode == 3 {
            crate::DeviceIdentity::new(785, 555)
                .unwrap()
                .with_bip_port(2, 18, Ipv4Addr::LOCALHOST, 0)
                .unwrap()
        } else {
            id
        };
        let mut endpoint = Node::builder(link)
            .device(id)
            .database(db)
            .registered_network_port(port())
            .server(read_only_server())
            .build()
            .await
            .unwrap();
        let (error, handed_back) = endpoint.start().await.unwrap_err().into_parts();
        assert!(endpoint.bip_local_address().is_none());
        // A link that won't start ends the session, whose start hands the
        // database back (#2766); the other refusals come before the link
        // starts, and the session keeps it.
        let mut db = if mode == 1 {
            let error = error.to_string();
            assert!(
                error.contains("foreign-device mode needs TTL > 0"),
                "{error}"
            );
            handed_back.expect("the database comes back")
        } else {
            assert!(handed_back.is_none(), "{error}");
            let held = endpoint.database.take().unwrap();
            Arc::try_unwrap(held).ok().unwrap().into_inner()
        };
        assert!(db.remove(&port()).unwrap().is_some());
    }
    // A link of another kind: its build refuses the port (before #2617 PR
    // 5b the start did).
    let id = identity();
    let (transport, _peer) = bacnet_transport::loopback::LoopbackTransport::pair(vec![1], vec![2]);
    let built = Node::builder(Prebuilt::new(transport))
        .database(id.build_database().unwrap())
        .device(id)
        .registered_network_port(port())
        .server(read_only_server())
        .build()
        .await;
    let refused = built.map(drop).expect_err("a link of another kind");
    assert!(
        refused.to_string().contains("needs a B/IP or B/IPv6 link"),
        "{refused}"
    );
}

/// A BBMD or foreign-device endpoint registers its port in that mode and
/// serves the mode's rows (#939).
#[tokio::test]
async fn registered_port_publishes_the_bbmd_or_foreign_mode() {
    for bbmd in [true, false] {
        let stand_in = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let id = identity();
        let db = id.build_database().unwrap();
        let link = BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST).mode(if bbmd {
            BipMode::Bbmd(bacnet_transport::bip::BbmdOptions::default())
        } else {
            BipMode::Foreign(bacnet_transport::bip::ForeignDeviceConfig {
                bbmd: (Ipv4Addr::LOCALHOST, stand_in.local_addr().unwrap().port()).into(),
                renewal_interval: None,
                ttl: 60,
            })
        });
        // A server-only session before #2617 PR 5b: the node serves its
        // Device with the read-only server, and reads too.
        let mut endpoint = Node::builder(link)
            .device(id)
            .database(db)
            .registered_network_port(port())
            .server(read_only_server())
            .build()
            .await
            .unwrap();
        endpoint.start().await.unwrap();
        let address = endpoint.bip_local_address().unwrap();
        let peer = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let (_, mode) = read(&peer, address, port(), P::BACNET_IP_MODE).await;
        assert_eq!(mode, PropertyValue::Enumerated(if bbmd { 2 } else { 1 }));
        let (property, expected) = if bbmd {
            (
                P::BBMD_ACCEPT_FD_REGISTRATIONS,
                PropertyValue::Boolean(false),
            )
        } else {
            (P::FD_SUBSCRIPTION_LIFETIME, PropertyValue::Unsigned(60))
        };
        assert_eq!(read(&peer, address, port(), property).await.1, expected);
        endpoint.stop().await.unwrap();
    }
}

#[tokio::test]
async fn registered_port_capacity_stays_independent_of_device_limit_and_row_order() {
    for full in [true, false] {
        let id = crate::DeviceIdentity::new(785, 555)
            .unwrap()
            .with_max_apdu(480)
            .unwrap()
            .with_bip_port(2, 17, Ipv4Addr::LOCALHOST, 0)
            .unwrap()
            .with_bip_port(1, 91, Ipv4Addr::LOCALHOST, 11)
            .unwrap();
        let db = id.build_database().unwrap();
        let mut owner = if full {
            let mut config = crate::identity::server_config(&id);
            config.registered_network_port = Some(port());
            Owner::Server(Box::new(
                bacnet_server::server::BACnetServer::start(
                    config,
                    db,
                    BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST),
                )
                .await
                .unwrap(),
            ))
        } else {
            let mut endpoint =
                Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST))
                    .device(id)
                    .database(db)
                    .registered_network_port(port())
                    .server(read_only_server())
                    .build()
                    .await
                    .unwrap();
            endpoint.start().await.unwrap();
            Owner::Endpoint(Box::new(endpoint))
        };
        let peer = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = owner.address();
        assert_eq!(
            read(&peer, address, wildcard(), P::APDU_LENGTH).await,
            (port(), PropertyValue::Unsigned(1476))
        );
        assert_eq!(
            read(&peer, address, device(), P::MAX_APDU_LENGTH_ACCEPTED)
                .await
                .1,
            PropertyValue::Unsigned(480)
        );
        owner.stop().await;
    }
}
