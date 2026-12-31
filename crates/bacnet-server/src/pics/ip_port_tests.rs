//! The PICS section for a B/IP port's Command (#3014): there at protocol
//! revision 24 for a port whose owner activates changes, and nowhere else.

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::host::NetworkPorts;
use bacnet_objects::network_port::{BipPortConfig, NetworkPortObject};
use bacnet_types::bip_port::{BipPortMode, IpMulticast};
use bacnet_types::enums::{NetworkPortCommand, ObjectType, PropertyIdentifier as P};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::protocol_revision::ProtocolRevision;
use std::sync::Arc;

use crate::pics::{Pics, PicsConfig, PicsGenerator};
use crate::server::ServerConfig;

struct Group;
impl IpMulticast for Group {
    fn group(&self) -> [u8; 4] {
        [239, 255, 94, 1]
    }
    fn can_change(&self) -> bool {
        true
    }
}

/// The PICS of a database claiming `claimed` with a NORMAL B/IP port, 7,
/// whose multicast group its owner changes when `activation` says so.
fn pics(claimed: ProtocolRevision, activation: bool) -> Pics {
    let oid = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 7).unwrap();
    let ip = [127, 0, 0, 1];
    let config = BipPortConfig {
        ip_address: ip,
        ..Default::default()
    };
    let mut db = ObjectDatabase::with_protocol_revision(claimed);
    db.add(Box::new(
        NetworkPortObject::new_bip(7, "NP", config).unwrap(),
    ))
    .unwrap();
    let (_, _lease) = db.reserve_bip_port(oid, ip, 47808).unwrap();
    db.publish_bip_port(oid, ip, 47808, 1476, BipPortMode::Normal)
        .unwrap();
    db.set_network_port_multicast(oid, Some(Arc::new(Group)))
        .unwrap();
    db.set_network_port_activation(oid, activation).unwrap();
    PicsGenerator::new(&db, &ServerConfig::default(), &PicsConfig::default()).generate()
}

#[test]
fn a_port_that_takes_changes_declares_its_command_values_from_24() {
    let generated = pics(ProtocolRevision::R24, true);
    let [port] = generated.ip_ports.as_slice() else {
        panic!("one port: {:?}", generated.ip_ports);
    };
    assert_eq!(port.instance, 7);
    let both = [
        NetworkPortCommand::DISCARD_CHANGES,
        NetworkPortCommand::VALIDATE_CHANGES,
    ];
    assert_eq!(port.commands, both);
    for (said, supported, others) in [
        (
            generated.generate_text(),
            "  Command values supported:      DISCARD_CHANGES, VALIDATE_CHANGES\n",
            "  Other Command values:          refused\n",
        ),
        (
            generated.generate_markdown(),
            "| Command values supported | DISCARD_CHANGES, VALIDATE_CHANGES |\n",
            "| Other Command values | refused |\n",
        ),
    ] {
        assert!(said.contains("BACnet/IP Port Commands (Clause 12.56.14), port 7"));
        assert!(said.contains(supported) && said.contains(others), "{said}");
    }
    let ports = &generated.supported_object_types;
    let port = (ports.iter())
        .find(|support| support.object_type == ObjectType::NETWORK_PORT)
        .unwrap();
    for (property, writable) in [(P::COMMAND, true), (P::COMMAND_VALIDATION_RESULT, false)] {
        let row = (port.supported_properties.iter())
            .find(|row| row.property_id == property)
            .unwrap();
        assert_eq!(row.access.writable, writable, "{property}");
    }
}

#[test]
fn a_port_without_the_command_declares_none() {
    for (claimed, activation) in [
        (ProtocolRevision::R22, true),
        (ProtocolRevision::R23, true),
        (ProtocolRevision::R24, false),
    ] {
        let generated = pics(claimed, activation);
        assert!(generated.ip_ports.is_empty(), "{claimed:?} {activation}");
        for said in [generated.generate_text(), generated.generate_markdown()] {
            assert!(!said.contains("Port Commands"), "{said}");
            assert!(!said.contains("VALIDATE_CHANGES"), "{said}");
        }
    }
}
