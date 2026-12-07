//! The BACnet/SC port a declared entry builds, whose Network_Type follows
//! the claim, and which declared ports belong to an SC link (#2852).
use super::*;
use crate::network_port::{NetworkPortObject, SC_PROPRIETARY_NETWORK_TYPE};
use bacnet_types::MacAddr;

const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
const SECURE_CONNECT: u32 = NetworkType::SECURE_CONNECT.to_raw();

/// A device claiming `claimed`, with the Device_UUID a device with a
/// BACnet/SC port needs (Table 12-13, footnote 21).
fn identity(claimed: ProtocolRevision) -> DeviceIdentity {
    DeviceIdentity::new(2852, 42)
        .unwrap()
        .with_protocol_revision(claimed)
        .with_device_uuid([7; 16])
}

/// `identity`'s database at 23, claiming `claimed` past the SC port's
/// refusal of 24 when `claimed` is 24 (design note §4.3).
fn built(identity: &DeviceIdentity, claimed: ProtocolRevision) -> ObjectDatabase {
    let below = identity
        .clone()
        .with_protocol_revision(claimed.min(ProtocolRevision::R23));
    let mut db = below.build_database().unwrap();
    db.claim_past_sc_refusal_for_tests(claimed);
    db
}

fn network_type(db: &ObjectDatabase, instance: u32) -> PropertyValue {
    let oid = ObjectIdentifier::new(ObjectType::NETWORK_PORT, instance).unwrap();
    db.get(&oid)
        .expect("the declared port")
        .read_property(P::NETWORK_TYPE, None)
        .unwrap()
}

/// `entry` with another network type and MAC.
fn retyped(entry: &NetworkPortEntry, network_type: NetworkType, mac: &[u8]) -> NetworkPortEntry {
    NetworkPortEntry {
        network_type: network_type.to_raw(),
        mac: MacAddr::from_slice(mac),
        // Only an SC entry carries a profile; `None` on one is the default.
        sc: None,
        ..entry.clone()
    }
}

/// Annex AB.1.8 as Addendum cc amends it: our proprietary type below 24
/// and SECURE_CONNECT from 24. The port refuses claim 24 for now (#2852),
/// so at 24 it is read past that refusal.
#[test]
fn an_sc_port_reads_64_below_24_and_secure_connect_from_24() {
    assert_eq!(SC_PROPRIETARY_NETWORK_TYPE.to_raw(), 64);
    for (claimed, expected) in [
        (ProtocolRevision::R22, 64),
        (ProtocolRevision::R23, 64),
        (ProtocolRevision::R24, SECURE_CONNECT),
    ] {
        let identity = identity(claimed).with_sc_port(2, 20, VMAC).unwrap();
        assert_eq!(
            network_type(&built(&identity, claimed), 2),
            PropertyValue::Enumerated(expected),
            "{claimed}"
        );
        let below = identity
            .clone()
            .with_protocol_revision(claimed.min(ProtocolRevision::R23));
        let mut assembled = build_database_with_extra(&below, Vec::new()).unwrap();
        assembled.claim_past_sc_refusal_for_tests(claimed);
        assert_eq!(
            network_type(&assembled, 2),
            PropertyValue::Enumerated(expected),
            "{claimed}"
        );
    }
}

/// An entry declared SECURE_CONNECT by hand builds the port `sc` builds:
/// what it reads follows the claim, not the entry.
#[test]
fn a_secure_connect_entry_builds_the_same_port() {
    let declared = retyped(
        &NetworkPortEntry::sc(2, 20, VMAC),
        NetworkType::SECURE_CONNECT,
        &VMAC,
    );
    for &claimed in ProtocolRevision::LADDER {
        let by_hand = identity(claimed)
            .with_network_port(declared.clone())
            .unwrap();
        let by_sc = identity(claimed).with_sc_port(2, 20, VMAC).unwrap();
        assert_eq!(
            network_type(&built(&by_hand, claimed), 2),
            network_type(&built(&by_sc, claimed), 2),
            "{claimed}"
        );
    }
}

/// The claim a database tells the port moves its type both ways (24
/// past the port's refusal of it for now).
#[test]
fn the_type_follows_the_database_s_claim_up_and_down() {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    let port = NetworkPortObject::new_sc(2, "port-2", 20, VMAC, 1476).unwrap();
    db.add(Box::new(port)).unwrap();
    assert_eq!(network_type(&db, 2), PropertyValue::Enumerated(64));
    db.claim_past_sc_refusal_for_tests(ProtocolRevision::R24);
    assert_eq!(
        network_type(&db, 2),
        PropertyValue::Enumerated(SECURE_CONNECT)
    );
    db.set_protocol_revision(ProtocolRevision::R22).unwrap();
    assert_eq!(network_type(&db, 2), PropertyValue::Enumerated(64));
}

/// Only an SC port's type moves: B/IP, Ethernet and a VIRTUAL loopback
/// read the type they were declared with at every claim.
#[test]
fn other_ports_keep_their_type_at_every_claim() {
    let sc = NetworkPortEntry::sc(9, 90, VMAC);
    let ports = [
        (NetworkPortEntry::bip(1, 10, Ipv4Addr::LOCALHOST, 47808), 5),
        (retyped(&sc, NetworkType::ETHERNET, &[3; 6]), 0),
        (retyped(&sc, NetworkType::VIRTUAL, &[4]), 7),
    ];
    for &claimed in ProtocolRevision::LADDER {
        let mut identity = identity(claimed);
        for (instance, (entry, _)) in (1..).zip(&ports) {
            let entry = NetworkPortEntry {
                instance,
                ..entry.clone()
            };
            identity = identity.with_network_port(entry).unwrap();
        }
        let db = identity.build_database().unwrap();
        for (instance, (_, expected)) in (1..).zip(&ports) {
            assert_eq!(
                network_type(&db, instance),
                PropertyValue::Enumerated(*expected),
                "{claimed} port {instance}"
            );
        }
    }
}

/// An SC port's MAC is its six-octet VMAC (Annex AB): an entry of either
/// SC type with another length is refused, so no SC port escapes the
/// identity checks by its MAC's length.
#[test]
fn an_sc_entry_needs_a_six_octet_vmac() {
    let sc = NetworkPortEntry::sc(2, 20, VMAC);
    for network_type in [SC_PROPRIETARY_NETWORK_TYPE, NetworkType::SECURE_CONNECT] {
        for mac in [&[][..], &[1, 2, 3][..], &[1; 5][..], &[1; 7][..]] {
            let entry = retyped(&sc, network_type, mac);
            match entry.build_object() {
                Err(Error::InvalidConfig(why)) => {
                    assert!(why.to_string().contains("6-octet VMAC"), "{why}");
                }
                Err(other) => panic!("expected a configuration refusal, got {other:?}"),
                Ok(_) => panic!("{entry:?} built"),
            }
            assert!(
                identity(ProtocolRevision::R22)
                    .with_network_port(entry)
                    .is_err()
            );
        }
    }
}

/// The ports of an SC link are those declared as SC ports, of either type,
/// all of them: two are two candidates. A VIRTUAL loopback is not one, and
/// neither is another link's port whose MAC has six octets.
#[test]
fn an_sc_link_s_ports_are_those_declared_as_sc_ports() {
    let sc = NetworkPortEntry::sc(2, 20, VMAC);
    let secure_connect = NetworkPortEntry {
        instance: 3,
        ..retyped(&sc, NetworkType::SECURE_CONNECT, &[9; 6])
    };
    let loopback = NetworkPortEntry {
        instance: 4,
        ..retyped(&sc, NetworkType::VIRTUAL, &[1])
    };
    let ethernet = NetworkPortEntry {
        instance: 5,
        ..retyped(&sc, NetworkType::ETHERNET, &[5; 6])
    };
    let bip = NetworkPortEntry::bip(1, 10, Ipv4Addr::LOCALHOST, 47808);
    let ports = [bip, sc, secure_connect, loopback, ethernet];
    let listed: Vec<u32> = sc_link_ports(&ports)
        .unwrap()
        .map(|port| port.instance)
        .collect();
    assert_eq!(listed, [2, 3]);
    let flags: Vec<bool> = ports.iter().map(NetworkPortEntry::is_sc_port).collect();
    assert_eq!(flags, [false, true, true, false, false]);
    // An identity without one lists none.
    assert_eq!(sc_link_ports(&ports[..1]).unwrap().count(), 0);
    assert_eq!(sc_link_ports(&[]).unwrap().count(), 0);
    // An entry no identity would take (an SC type with a MAC that is no
    // VMAC; `build_object` refuses it) is not an SC link's port either.
    let short = retyped(&ports[1], NetworkType::SECURE_CONNECT, &VMAC[..3]);
    assert!(!short.is_sc_port());
}

/// A VIRTUAL entry with a six-octet MAC beside an SC link is refused, by
/// its instance: the SC port declared as this stack once declared it,
/// which the identity checks would otherwise not compare. A loopback's
/// shorter or longer MAC is not.
#[test]
fn a_virtual_entry_with_a_six_octet_mac_is_refused_by_name() {
    let sc = NetworkPortEntry::sc(2, 20, VMAC);
    let old = NetworkPortEntry {
        instance: 7,
        ..retyped(&sc, NetworkType::VIRTUAL, &VMAC)
    };
    for ports in [vec![old.clone()], vec![sc.clone(), old.clone()]] {
        match sc_link_ports(&ports) {
            Err(Error::InvalidConfig(why)) => {
                let why = why.to_string();
                assert!(why.contains("Network Port 7 is VIRTUAL"), "{why}");
                assert!(why.contains("NetworkPortEntry::sc"), "{why}");
            }
            Err(other) => panic!("expected a configuration refusal, got {other:?}"),
            Ok(_) => panic!("a six-octet VIRTUAL entry was taken"),
        }
    }
    for mac in [&[1; 5][..], &[1; 7][..]] {
        let loopback = retyped(&old, NetworkType::VIRTUAL, mac);
        let listed: Vec<u32> = sc_link_ports(&[sc.clone(), loopback])
            .unwrap()
            .map(|port| port.instance)
            .collect();
        assert_eq!(listed, [2], "{mac:?}");
    }
}

/// The start check: on a link whose VMAC is known, every SC port must carry
/// it, and the refusal names the first that doesn't; beside one whose VMAC
/// is a router's, only the VIRTUAL refusal is made.
#[test]
fn every_sc_port_must_carry_a_known_vmac() {
    let ours = NetworkPortEntry::sc(2, 20, VMAC);
    let other = NetworkPortEntry {
        instance: 3,
        ..retyped(&ours, NetworkType::SECURE_CONNECT, &[9; 6])
    };
    let refusal = |ports: &[NetworkPortEntry], vmac| match check_sc_link_ports(ports, vmac) {
        Err(Error::InvalidConfig(why)) => why.to_string(),
        other => panic!("expected a configuration refusal, got {other:?}"),
    };
    for ports in [[ours.clone(), other.clone()], [other.clone(), ours.clone()]] {
        let why = refusal(&ports, Some(&VMAC[..]));
        assert!(
            why.contains("Network Port 3 is a BACnet/SC port whose VMAC is not the link's"),
            "{why}"
        );
        // The router's VMAC is not known here, so neither is compared.
        check_sc_link_ports(&ports, None).unwrap();
    }
    check_sc_link_ports(std::slice::from_ref(&ours), Some(&VMAC[..])).unwrap();
    check_sc_link_ports(&[], Some(&VMAC[..])).unwrap();
    let old = retyped(&ours, NetworkType::VIRTUAL, &VMAC);
    for vmac in [Some(&VMAC[..]), None] {
        let why = refusal(std::slice::from_ref(&old), vmac);
        assert!(why.contains("Network Port 2 is VIRTUAL"), "{why}");
    }
}
