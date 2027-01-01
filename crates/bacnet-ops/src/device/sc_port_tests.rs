//! A BACnet/SC port's certificate steps where they stop before a change
//! (#2852): another object, and a port of another network type. The steps over real TLS against a device at
//! revision 24 are `bacnet-integration-tests`' `sc_port_certificates`.

use std::net::Ipv4Addr;

use bacnet_objects::device_identity::{
    DeviceIdentity, NetworkPortEntry, build_database_with_extra,
};
use bacnet_server::server::BACnetServer;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{ConfirmedServiceChoice, NetworkType, ObjectType};
use bacnet_types::primitives::ObjectIdentifier;

use super::test_bus::{Bus, N, at, client, requests, stop};
use crate::error::OpsError;
use crate::sc_port::ScPortFault;

/// A device with a B/IP port 1 and a BACnet/SC port 2, claiming the
/// revision a device has by default.
async fn ported(port: TestTransport) -> BACnetServer<TestTransport> {
    let identity = DeviceIdentity::new(N, 42)
        .unwrap()
        .with_device_uuid([0x28; 16])
        .with_network_port(NetworkPortEntry::bip(
            1,
            10,
            Ipv4Addr::new(10, 0, 0, 2),
            47808,
        ))
        .unwrap()
        .with_network_port(NetworkPortEntry::sc(2, 20, [0x02, 0, 0, 0, 0, 0x01]))
        .unwrap();
    let database = build_database_with_extra(&identity, Vec::new()).unwrap();
    BACnetServer::generic_builder()
        .device(identity)
        .database(database)
        .transport(port)
        .build()
        .await
        .unwrap()
}

fn port(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, instance).unwrap()
}

#[tokio::test(start_paused = true)]
async fn another_object_is_refused_with_nothing_sent() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let lab = ported(bus.port(2)).await;
    let device = client.device(at(2)).await.unwrap();
    let before = sent.len();
    let ai = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
    for error in [
        device.sc_port(ai).await.unwrap_err(),
        device.validate_sc_port(ai).await.unwrap_err(),
    ] {
        let OpsError::ScPort(ScPortFault::NotScPort {
            port,
            network_type: None,
        }) = error
        else {
            panic!("{error:?}");
        };
        assert_eq!(port, ai);
    }
    assert_eq!(sent.len(), before);
    stop(vec![lab]).await;
}

/// A B/IP port is read and refused for its network type, and so is a
/// BACnet/SC port of a device claiming a revision before 24, which reports
/// a vendor's network type and has no certificate Files. Neither is
/// written.
#[tokio::test(start_paused = true)]
async fn a_port_of_another_network_type_is_refused_after_the_read() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let lab = ported(bus.port(2)).await;
    let device = client.device(at(2)).await.unwrap();
    for (instance, kind) in [(1, NetworkType::IPV4), (2, NetworkType::from_raw(64))] {
        let error = device.sc_port(port(instance)).await.unwrap_err();
        let OpsError::ScPort(ScPortFault::NotScPort { network_type, .. }) = &error else {
            panic!("{error:?}");
        };
        assert_eq!(*network_type, Some(kind));
        assert!(
            error.to_string().contains("revision 24 or later"),
            "{error}"
        );
    }
    let writes = requests(&sent, ConfirmedServiceChoice::WRITE_PROPERTY, 2);
    assert_eq!(writes, 0);
    stop(vec![lab]).await;
}
