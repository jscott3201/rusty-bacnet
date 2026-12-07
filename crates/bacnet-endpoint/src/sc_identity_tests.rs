//! The SC endpoint builder's identity check and the link's (#2852): one
//! rule for which declared ports are the link's
//! (`bacnet_objects::device_identity::sc_link_ports`), every one of them
//! must carry the link's VMAC, and a port declared VIRTUAL with a
//! VMAC-sized MAC is refused by name.
use super::*;
use crate::identity::{DeviceIdentity, NetworkPortEntry};
use bacnet_transport::link::LinkSpec;
use bacnet_transport::sc::LoopbackWebSocket;
use bacnet_types::enums::NetworkType;

const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
const UUID: [u8; 16] = [0x42; 16];

/// A port declared by hand: `instance`, `network_type`, `mac`.
fn port(instance: u32, network_type: NetworkType, mac: &[u8]) -> NetworkPortEntry {
    NetworkPortEntry {
        instance,
        network_type: network_type.to_raw(),
        mac: MacAddr::from_slice(mac),
        ..NetworkPortEntry::sc(instance, 20, VMAC)
    }
}

fn identity(ports: &[NetworkPortEntry]) -> DeviceIdentity {
    let mut identity = DeviceIdentity::new(2852, 42)
        .unwrap()
        .with_device_uuid(UUID);
    for port in ports {
        identity = identity.with_network_port(port.clone()).unwrap();
    }
    identity
}

/// The builder's verdict on `ports` and, when it takes them, the link's on
/// what the builder tells it; both must agree.
fn check(ports: &[NetworkPortEntry]) -> Result<Vec<MacAddr>, String> {
    let builder = ScEndpointBuilder::new(VMAC, UUID).device(identity(ports));
    let macs = builder
        .check_identity()
        .map_err(|error| error.to_string())?;
    let link = ScSocketLink::new(LoopbackWebSocket::pair().0, VMAC, UUID);
    link.validate(builder.link_node(&macs))
        .map_err(|error| format!("the link refused what the builder took: {error}"))?;
    Ok(macs)
}

/// The three cases of the #2852 comment: a SECURE_CONNECT port with
/// another VMAC is refused, one with the link's is taken, and a VIRTUAL
/// loopback is not compared.
#[test]
fn a_secure_connect_port_is_compared_and_a_loopback_is_not() {
    let other = port(2, NetworkType::SECURE_CONNECT, &[9; 6]);
    let refused = check(std::slice::from_ref(&other)).unwrap_err();
    assert!(refused.contains("SC port 2 VMAC must equal"), "{refused}");

    let ours = port(2, NetworkType::SECURE_CONNECT, &VMAC);
    assert_eq!(
        check(std::slice::from_ref(&ours)).unwrap(),
        [MacAddr::from_slice(&VMAC)]
    );

    let loopback = port(3, NetworkType::VIRTUAL, &[1]);
    assert!(check(std::slice::from_ref(&loopback)).unwrap().is_empty());
    assert_eq!(check(&[loopback, ours]).unwrap().len(), 1);
}

/// An SC port of our proprietary type, as `with_sc_port` declares one, is
/// compared the same way.
#[test]
fn a_port_from_with_sc_port_is_compared() {
    let ours = NetworkPortEntry::sc(2, 20, VMAC);
    assert_eq!(check(&[ours]).unwrap().len(), 1);
    let refused = check(&[NetworkPortEntry::sc(2, 20, [9; 6])]).unwrap_err();
    assert!(refused.contains("SC port 2 VMAC must equal"), "{refused}");
}

/// Every declared candidate must agree with the link (#2852, decision 9):
/// two that disagree are refused, whichever comes first, and the refusal
/// names the one that differs.
#[test]
fn two_candidates_that_disagree_are_refused() {
    let ours = NetworkPortEntry::sc(2, 20, VMAC);
    let other = port(3, NetworkType::SECURE_CONNECT, &[9; 6]);
    for ports in [[ours.clone(), other.clone()], [other.clone(), ours.clone()]] {
        let refused = check(&ports).unwrap_err();
        assert!(refused.contains("SC port 3 VMAC must equal"), "{refused}");
    }
    let both = [ours, port(3, NetworkType::SECURE_CONNECT, &VMAC)];
    assert_eq!(check(&both).unwrap().len(), 2);
}

/// A VIRTUAL entry with a six-octet MAC on a device with an SC link is
/// refused, naming it: almost certainly the SC port declared the old way.
#[test]
fn a_six_octet_virtual_entry_is_refused_by_name() {
    let old = port(2, NetworkType::VIRTUAL, &VMAC);
    let refused = check(std::slice::from_ref(&old)).unwrap_err();
    assert!(
        refused.contains("Network Port 2 is VIRTUAL with a 6-octet MAC"),
        "{refused}"
    );
    // Beside a port that agrees, too.
    let refused = check(&[NetworkPortEntry::sc(3, 20, VMAC), old]).unwrap_err();
    assert!(refused.contains("Network Port 2"), "{refused}");
}

/// An identity with no ports, and no identity at all, tell the link of
/// none.
#[test]
fn no_sc_port_means_nothing_to_compare() {
    assert!(check(&[]).unwrap().is_empty());
    let builder = ScEndpointBuilder::new(VMAC, UUID);
    assert!(builder.check_identity().unwrap().is_empty());
    assert!(builder.link_node(&[]).sc_port_macs().is_empty());
}
