//! The PICS section for a BACnet/SC port a peer can change (#2852): what
//! it declares at protocol revision 24, that it lists nothing a server
//! takes no changes to, and that it is absent below.

use bacnet_objects::host::{ScPortChangeSteps, ScPortPublication};
use std::sync::Arc;

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::network_port::{NetworkPortObject, ScHubFunction, ScPortProfile};
use bacnet_types::enums::{ObjectType, PropertyIdentifier as P, ScHubConnectorState};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::protocol_revision::ProtocolRevision;
use bacnet_types::sc_port::{ScHubFunctionStatus, ScPortSettings, ScPortStatus};

use crate::device_view::DeviceExecution;
use crate::mutation::MutationPolicy;
use crate::pics::{Pics, PicsConfig, PicsGenerator};
use crate::policy::FnPolicy;
use crate::sc_port_change::ScPortActivation::{self, Activates};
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

/// The PICS of a database claiming `claimed` whose port 3 a server holds
/// that decided `activation` at its start, its declaration lending a hub
/// with `hub`; with no `activation`, the PICS of the database alone.
fn pics(
    claimed: ProtocolRevision,
    hub: bool,
    config: &ServerConfig,
    activation: Option<ScPortActivation>,
) -> Pics {
    pics_held(claimed, hub, config, activation.clone(), activation)
}

/// As [`pics`], for a port held by a server that decided `held`, with the
/// generator told `activation`.
fn pics_held(
    claimed: ProtocolRevision,
    hub: bool,
    config: &ServerConfig,
    held: Option<ScPortActivation>,
    activation: Option<ScPortActivation>,
) -> Pics {
    let mut profile = ScPortProfile::default();
    if hub {
        profile = profile.with_hub_function(ScHubFunction::new(Arc::new(Hub)));
    }
    let port = NetworkPortObject::new_sc_with_profile(3, "SC", 0, [2; 6], 1476, profile).unwrap();
    let mut db = ObjectDatabase::with_protocol_revision(claimed);
    db.add(Box::new(port)).unwrap();
    let pems = bacnet_objects::host::ScCertificatePems::default();
    db.publish_sc_ports(Some(Arc::new(Link)), &pems, [0; 16])
        .unwrap();
    let _owner = held
        .as_ref()
        .and_then(|activation| db.own_sc_ports(activation.activates()));
    let oid = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap();
    assert!(db.get(&oid).is_some());
    let settings = PicsConfig::default();
    let generator = PicsGenerator::new(&db, config, &settings);
    match activation {
        Some(activation) => generator
            .for_server(DeviceExecution::FullServer { time_sync: true })
            .with_sc_port_activation(activation)
            .generate(),
        None => generator.generate(),
    }
}

/// The value the text rendering of `generated` gives `item`.
fn declared(generated: &Pics, item: &str) -> String {
    let text = generated.generate_text();
    let line = (text.lines())
        .find_map(|line| line.trim_start().strip_prefix(item)?.strip_prefix(':'))
        .unwrap_or_else(|| panic!("{item}: {text}"));
    line.trim().to_owned()
}

#[test]
fn a_port_at_24_declares_what_a_peer_may_change() {
    let config = ServerConfig::default();
    let generated = pics(ProtocolRevision::R24, false, &config, Some(Activates));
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
            "none allowed: the device has no policy that could allow one",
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
        policy: Some(Arc::new(FnPolicy::new().sc_port_change(|_| false))),
        ..Default::default()
    };
    let generated = pics(ProtocolRevision::R24, true, &config, Some(Activates));
    assert!(generated.sc_ports[0].lends_hub && generated.sc_ports[0].asks_policy);
    for said in [generated.generate_text(), generated.generate_markdown()] {
        assert!(said.contains("the device's policy, asked about each one"));
        assert!(said.contains("refused by a local rule: the port lends its hub function"));
        assert!(!said.contains("writable; a change waits"));
    }
}

/// The policy is said to be asked only where the server asks it: not one
/// that decides no such change, and not one that a mutation policy
/// refusing every write stands before.
#[test]
fn a_policy_nothing_asks_is_not_declared() {
    let decides = || FnPolicy::new().sc_port_change(|_| true);
    for (policy, mutation_policy, asked) in [
        (decides(), MutationPolicy::Permissive, true),
        (decides(), MutationPolicy::DenyAll, false),
        (FnPolicy::new(), MutationPolicy::Permissive, false),
        (
            FnPolicy::new().mutation(|_| true),
            MutationPolicy::Permissive,
            false,
        ),
    ] {
        let config = ServerConfig {
            policy: Some(Arc::new(Arc::new(policy))),
            mutation_policy,
            ..Default::default()
        };
        let generated = pics(ProtocolRevision::R24, false, &config, Some(Activates));
        assert_eq!(generated.sc_ports[0].asks_policy, asked);
        let said = declared(&generated, "Changes by a peer");
        assert_eq!(said.contains("the device's policy, asked"), asked, "{said}");
        assert_eq!(said.contains("none allowed"), !asked, "{said}");
    }
}

/// A server that puts no change into effect says so and why, whatever its
/// policy would allow, and lists nothing a peer could change; so does a
/// PICS with no server to ask. What the storage said stays out of both
/// renderings.
#[test]
fn with_activation_off_nothing_is_declared_changeable() {
    let config = ServerConfig {
        policy: Some(Arc::new(FnPolicy::new().sc_port_change(|_| true))),
        ..Default::default()
    };
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap();
    let refused = ScPortActivation::StorageRefused {
        port,
        error: "/var/lib/device/port is not writable".into(),
    };
    for (activation, why) in [
        (Some(refused), "could not save to the port's storage"),
        (Some(ScPortActivation::NotConfigured), "has no storage"),
        (
            Some(ScPortActivation::NoPortTakesChanges),
            "another server holds the BACnet/SC ports",
        ),
        (None, "the start of the device's server decides"),
    ] {
        for hub in [false, true] {
            let generated = pics(ProtocolRevision::R24, hub, &config, activation.clone());
            let [port] = generated.sc_ports.as_slice() else {
                panic!("one port: {:?}", generated.sc_ports);
            };
            assert_eq!(port.activation, activation);
            assert!(port.writable_rows.is_empty());
            assert_eq!(declared(&generated, "Rows that change the port"), "none");
            assert_eq!(declared(&generated, "Certificate File data"), "read-only");
            assert_eq!(declared(&generated, "Command values supported"), "none");
            let said = declared(&generated, "Changes by a peer");
            assert!(said.contains(why), "{said}");
            for said in [generated.generate_text(), generated.generate_markdown()] {
                assert!(!said.contains("VALIDATE_CHANGES"), "{said}");
                assert!(!said.contains("ACTIVATE_CHANGES"), "{said}");
                assert!(!said.contains("/var/lib"), "{said}");
            }
        }
    }
}

/// A PICS of a running server's database, made without asking the server,
/// can't say whether changes take effect. So it lists no row either,
/// although the rows are writable then.
#[test]
fn a_pics_not_told_the_activation_lists_no_row() {
    let config = ServerConfig::default();
    let told = pics(ProtocolRevision::R24, false, &config, Some(Activates));
    assert!(!told.sc_ports[0].writable_rows.is_empty());
    let untold = pics_held(ProtocolRevision::R24, false, &config, Some(Activates), None);
    assert!(untold.sc_ports[0].writable_rows.is_empty());
    assert_eq!(declared(&untold, "Rows that change the port"), "none");
}

/// Below 24 no peer changes the port: there is nothing to declare.
#[test]
fn below_24_there_is_no_section() {
    let config = ServerConfig::default();
    let generated = pics(ProtocolRevision::R23, false, &config, Some(Activates));
    assert!(generated.sc_ports.is_empty());
    assert!(!generated.generate_text().contains("Port Changes"));
    assert!(!generated.generate_markdown().contains("Port Changes"));
}
