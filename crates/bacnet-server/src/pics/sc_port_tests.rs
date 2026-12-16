//! The PICS section for a BACnet/SC port a peer can change (#2852): what
//! it declares at protocol revision 24 and that it is absent below.

use std::sync::Arc;

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::network_port::{NetworkPortObject, ScHubFunction, ScPortProfile};
use bacnet_types::enums::{ObjectType, PropertyIdentifier as P, ScHubConnectorState};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::protocol_revision::ProtocolRevision;
use bacnet_types::sc_port::{ScHubFunctionStatus, ScPortSettings, ScPortStatus};

use crate::pics::{Pics, PicsConfig, generate_pics};
use crate::policy::FnPolicy;
use crate::server::ServerConfig;

/// A running link whose port takes changes.
struct Link;
impl ScPortStatus for Link {
    fn hub_connector_state(&self) -> ScHubConnectorState {
        ScHubConnectorState::CONNECTED_TO_PRIMARY
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        None
    }
    fn settings(&self) -> Option<ScPortSettings> {
        let mut settings = ScPortSettings::default();
        settings.direct_initiate = true;
        Some(settings)
    }
    fn can_change(&self) -> bool {
        true
    }
}

struct Hub;
impl ScHubFunctionStatus for Hub {
    fn enabled(&self) -> bool {
        true
    }
    fn connections(&self) -> Vec<bacnet_types::constructed::BACnetSCHubFunctionConnection> {
        Vec::new()
    }
    fn failed_requests(&self) -> Vec<bacnet_types::constructed::BACnetSCFailedConnectionRequest> {
        Vec::new()
    }
}

/// The PICS of a database claiming `claimed` whose port 3 a server that
/// activates changes holds, its declaration lending a hub with `hub`.
fn pics(claimed: ProtocolRevision, hub: bool, config: &ServerConfig) -> Pics {
    let mut profile = ScPortProfile::default();
    if hub {
        profile = profile.with_hub_function(ScHubFunction::new(Arc::new(Hub)));
    }
    let port = NetworkPortObject::new_sc_with_profile(3, "SC", 0, [2; 6], 1476, profile).unwrap();
    let mut db = ObjectDatabase::with_protocol_revision(claimed);
    db.add(Box::new(port)).unwrap();
    let pems = bacnet_objects::database::ScCertificatePems::default();
    db.publish_sc_ports_internal(Some(Arc::new(Link)), &pems, [0; 16])
        .unwrap();
    let _owner = db.own_sc_ports_internal(true);
    let oid = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap();
    assert!(db.get(&oid).is_some());
    generate_pics(&db, config, &PicsConfig::default())
}

#[test]
fn a_port_at_24_declares_what_a_peer_may_change() {
    let generated = pics(ProtocolRevision::R24, false, &ServerConfig::default());
    let [port] = generated.sc_ports.as_slice() else {
        panic!("one port: {:?}", generated.sc_ports);
    };
    assert_eq!(port.instance, 3);
    assert_eq!(
        port.writable_rows,
        [P::COMMAND, P::SC_DIRECT_CONNECT_INITIATE_ENABLE]
    );
    assert!(!port.lends_hub);
    for said in [generated.generate_text(), generated.generate_markdown()] {
        assert!(said.contains("BACnet/SC Port Changes (Clause 12.56), port 3"));
        let commands = said
            .lines()
            .find(|line| line.contains("Command values supported"))
            .unwrap();
        assert!(commands.contains("VALIDATE_CHANGES"), "{commands}");
        assert!(!commands.contains("DISCARD"), "{commands}");
        for declared in [
            "COMMAND, SC_DIRECT_CONNECT_INITIATE_ENABLE",
            "writable; a change waits for ReinitializeDevice ACTIVATE_CHANGES",
            "none allowed: the device has no policy",
            "required: an activated change is saved before it takes effect",
            "GENERATE_CSR_FILE is not supported",
        ] {
            assert!(said.contains(declared), "{declared}: {said}");
        }
    }
}

/// With a policy the PICS says it decides; with a hub lent it names the
/// local rule that refuses certificates, whose Files read writable.
#[test]
fn a_policy_and_a_lent_hub_are_declared() {
    let config = ServerConfig {
        policy: Some(Arc::new(FnPolicy::new())),
        ..Default::default()
    };
    let generated = pics(ProtocolRevision::R24, true, &config);
    assert!(generated.sc_ports[0].lends_hub && generated.sc_ports[0].has_policy);
    for said in [generated.generate_text(), generated.generate_markdown()] {
        assert!(said.contains("the device's policy, asked about each one"));
        assert!(said.contains("refused by a local rule: the port lends its hub function"));
        assert!(!said.contains("writable; a change waits"));
    }
}

/// Below 24 no peer changes the port: there is nothing to declare.
#[test]
fn below_24_there_is_no_section() {
    let generated = pics(ProtocolRevision::R23, false, &ServerConfig::default());
    assert!(generated.sc_ports.is_empty());
    assert!(!generated.generate_text().contains("Port Changes"));
    assert!(!generated.generate_markdown().contains("Port Changes"));
}
