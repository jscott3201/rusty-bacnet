//! The client the CLI joins a trunk with (#969).

use std::time::Duration;

use crate::destination;
use bacnet_client::client::Broadcast;
use bacnet_server::server::BACnetServer;
use bacnet_transport::mstp::{LoopbackSerial, MstpTransport};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use super::*;

/// A device with one object, AI:2 at 51, and the APDU limit of a
/// standard-frame MS/TP port.
fn server_database() -> (
    bacnet_objects::DeviceIdentity,
    bacnet_objects::database::ObjectDatabase,
) {
    use bacnet_objects::analog::AnalogInputObject;
    use bacnet_objects::device::{DeviceConfig, DeviceObject};
    let identity = bacnet_objects::DeviceIdentity::new(SERVER_INSTANCE, 260)
        .and_then(|identity| identity.with_max_apdu(480))
        .unwrap();
    let device = DeviceObject::new(DeviceConfig {
        identity: identity.clone(),
        ..Default::default()
    })
    .unwrap();
    let mut ai2 = AnalogInputObject::new(
        2,
        "Outside Air",
        bacnet_types::enums::EngineeringUnits::DEGREES_FAHRENHEIT,
    )
    .unwrap();
    ai2.set_present_value(51.0);
    let mut db = bacnet_objects::database::ObjectDatabase::new();
    db.add(Box::new(device)).unwrap();
    db.add(Box::new(ai2)).unwrap();
    (identity, db)
}

/// The settings reach the transport's configuration; the timing values
/// keep their defaults.
#[test]
fn the_settings_make_the_transport_config() {
    let args = MstpArgs {
        port: "/dev/ttyUSB0".into(),
        baud: 76_800,
        mac: 3,
        max_master: 10,
        max_info_frames: 4,
    };
    let config = args.config();
    assert_eq!(
        (
            config.this_station,
            config.max_master,
            config.max_info_frames
        ),
        (3, 10, 4)
    );
    assert_eq!(config.baud_rate, 76_800);
}

const SERVER_MAC: u8 = 1;
const CLIENT_MAC: u8 = 3;
const SERVER_INSTANCE: u32 = 4001;

/// The acceptance check: a client built with the CLI's MS/TP setup, at MAC
/// 3, finds a stack server at MAC 1 on a loopback line and reads from it,
/// by instance and by `mstp:1`, and the address reads back as `mstp:1`.
#[tokio::test]
async fn the_cli_client_discovers_and_reads_a_server_on_the_trunk() {
    let (server_line, client_line) = LoopbackSerial::pair();
    let settings = |mac| MstpArgs {
        port: "loopback".into(),
        baud: 38_400,
        mac,
        max_master: 3,
        max_info_frames: 1,
    };
    let (identity, database) = server_database();
    let mut server = BACnetServer::generic_builder()
        .device(identity)
        .database(database)
        .transport(MstpTransport::new(
            server_line,
            settings(SERVER_MAC).config(),
        ))
        .build()
        .await
        .unwrap();
    let mode = bacnet_transport::mstp::MstpExecutionMode::dedicated_thread();
    let (client, diagnostics) = build_client_on(client_line, &settings(CLIENT_MAC), 6000, 0, mode)
        .await
        .unwrap();
    assert_eq!(client.local_mac(), [CLIENT_MAC]);
    let style = bacnet_ops::target::AddressStyle::of(client.transport());
    assert_eq!(style, bacnet_ops::target::AddressStyle::Mstp);

    let deadline = Duration::from_secs(30);
    let device = tokio::time::timeout(deadline, async {
        loop {
            client.who_is(Broadcast::Global, None).await.unwrap();
            for _ in 0..20 {
                if let Some(device) = client.get_device(SERVER_INSTANCE).await.unwrap() {
                    return device;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    })
    .await
    .expect("the server answered the Who-Is");
    assert_eq!(device.mac_address.as_slice(), [SERVER_MAC]);
    assert_eq!(style.format(&device.mac_address), "mstp:1");

    let ai2 = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 2).unwrap();
    for target in ["4001", "mstp:1", "mstp:0x01"] {
        let to = destination::resolve(&client, target, Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(to.address.mac(), [SERVER_MAC], "{target}");
        let ack = to
            .read_property(&client, ai2, PropertyIdentifier::PRESENT_VALUE, None)
            .await
            .unwrap();
        let (value, _) =
            bacnet_encoding::primitives::decode_application_value(&ack.property_value, 0).unwrap();
        assert_eq!(value, PropertyValue::Real(51.0), "{target}");
    }
    // A target in another transport's form is refused before sending.
    for other in [
        "10.0.0.1",
        "02:00:00:00:00:01",
        "bip6:5",
        "mstp:255",
        "mstp:x",
    ] {
        assert!(
            destination::resolve(&client, other, Duration::from_secs(1))
                .await
                .is_err(),
            "{other}"
        );
    }

    // The node's state: in the ring with the server, not alone.
    let node = diagnostics.node_state().expect("published");
    assert!(!node.sole_master);
    assert!(diagnostics.snapshot().mac.token_rotations > 0);
    client.stop().await.unwrap();
    server.stop().await.unwrap();
}
