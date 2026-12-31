//! The PICS section for a B/IP or B/IPv6 port's Command (#3014): there at protocol
//! revision 24 for a port whose owner activates changes, and nowhere else.

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::host::NetworkPorts;
use bacnet_objects::network_port::{Bip6PortConfig, BipPortConfig, NetworkPortObject};
use bacnet_types::bip_port::{BipPortMode, ForeignRegistration, IpMulticast};
use bacnet_types::constructed::{BACnetHostAddress, BACnetHostNPort};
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

struct Registration;
impl ForeignRegistration for Registration {
    fn bbmd(&self) -> BACnetHostNPort {
        BACnetHostNPort {
            host: BACnetHostAddress::None,
            port: 0,
        }
    }
    fn subscription_lifetime(&self) -> u16 {
        60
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

/// The PICS at claim 24 of a database whose B/IPv6 port, 7, is a foreign
/// device its owner can move.
fn pics6() -> Pics {
    let oid = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 7).unwrap();
    let ip = std::net::Ipv6Addr::LOCALHOST.octets();
    let config = Bip6PortConfig {
        ip_address: ip,
        ..Default::default()
    };
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R24);
    db.add(Box::new(
        NetworkPortObject::new_bip6(7, "NP", config).unwrap(),
    ))
    .unwrap();
    let (config, _lease) = db.reserve_bip6_port(oid, ip, 47808).unwrap();
    let mode = BipPortMode::Foreign {
        registration: Arc::new(Registration),
    };
    let group = config.multicast_address;
    db.publish_bip6_port(oid, ip, 47808, [0, 0, 1], group, 1476, mode)
        .unwrap();
    db.set_network_port_activation(oid, true).unwrap();
    PicsGenerator::new(&db, &ServerConfig::default(), &PicsConfig::default()).generate()
}

/// Both kinds of port, under one heading that is true of each.
#[test]
fn a_port_that_takes_changes_declares_its_command_values_from_24() {
    for generated in [pics(ProtocolRevision::R24, true), pics6()] {
        declares_both_commands(&generated);
    }
}

fn declares_both_commands(generated: &Pics) {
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
        assert!(
            said.contains("- Network Port Commands (Clause 12.56.14), port 7 -")
                || said.contains("## Network Port Commands (Clause 12.56.14), port 7\n")
        );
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
