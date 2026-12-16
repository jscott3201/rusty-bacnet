//! The PICS section for a BACnet/SC port a peer can change (#2852, design
//! note §8): from protocol revision 24, what of the port a write may name,
//! the Command values it takes, who decides, where an activated change is
//! kept, and that a port lending its hub takes no certificates.
//!
//! The property rows above say what each row of the Network Port object
//! allows; they cannot say any of this, and a peer's write that a local
//! rule refuses has to be declared where a reader of the PICS finds it.

use bacnet_objects::database::ObjectDatabase;
use bacnet_types::enums::{NetworkPortCommand, PropertyIdentifier};
use bacnet_types::protocol_revision::ProtocolRevision;

use crate::server::ServerConfig;

/// The section's heading in both renderings; each port's block adds its
/// instance.
const HEADING: &str = "BACnet/SC Port Changes (Clause 12.56)";

/// What a peer may ask of one BACnet/SC port at protocol revision 24 or
/// later (#2852). [`Pics::sc_ports`](super::Pics::sc_ports) has one for
/// each such port of the database.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PicsScPort {
    /// The Network Port object's instance.
    pub instance: u32,
    /// The rows whose writes change the port: Command and each
    /// direct-connect setting its link was built for. Empty for a port
    /// whose server puts no changes into effect, such as one that isn't
    /// running.
    pub writable_rows: Vec<PropertyIdentifier>,
    /// Whether the port lends a hub function, whose certificates the
    /// application changes itself: every write to the port's certificate
    /// Files is refused then, although each reads Read_Only FALSE.
    pub lends_hub: bool,
    /// Whether the server was given a policy that could allow a change.
    /// Without one it refuses them all.
    pub has_policy: bool,
}

/// The Command values the port carries out.
const COMMANDS: [NetworkPortCommand; 1] = [NetworkPortCommand::VALIDATE_CHANGES];

/// The rows whose writes change the port, each decided by the server's
/// policy for BACnet/SC ports; the rows every Network Port has (Description,
/// Out_Of_Service) are written as any object's are.
const CHANGE_ROWS: [PropertyIdentifier; 3] = [
    PropertyIdentifier::COMMAND,
    PropertyIdentifier::SC_DIRECT_CONNECT_INITIATE_ENABLE,
    PropertyIdentifier::SC_DIRECT_CONNECT_ACCEPT_ENABLE,
];

/// The BACnet/SC ports of `db` that claim revision 24 or later.
pub(super) fn ports(db: &ObjectDatabase, config: &ServerConfig) -> Vec<PicsScPort> {
    db.sc_ports_at_start_internal()
        .into_iter()
        .filter(|port| port.claimed >= ProtocolRevision::R24)
        .map(|port| {
            let rows = db.get(&port.port).map(|object| object.property_metadata());
            let writable = |row: &PropertyIdentifier| {
                (rows.iter().flat_map(|rows| rows.iter()))
                    .any(|at| at.property_identifier == *row && at.write_capability.is_writable())
            };
            let writable_rows = CHANGE_ROWS.into_iter().filter(writable).collect();
            PicsScPort {
                instance: port.port.instance_number(),
                writable_rows,
                lends_hub: port.lends_hub,
                has_policy: config.policy.is_some(),
            }
        })
        .collect()
}

impl PicsScPort {
    /// The block as rows of item and declared value, in print order.
    fn rows(&self) -> [(&'static str, String); 6] {
        let list = |names: Vec<String>| match names.is_empty() {
            true => "none".to_owned(),
            false => names.join(", "),
        };
        let certificates = match self.lends_hub {
            true => {
                "refused by a local rule: the port lends its hub function, whose certificates \
                 change through the device's own configuration"
            }
            false => "writable; a change waits for ReinitializeDevice ACTIVATE_CHANGES",
        };
        let decides = match self.has_policy {
            true => "the device's policy, asked about each one; what it does not allow is refused",
            false => "none allowed: the device has no policy, and the default refuses them all",
        };
        [
            (
                "Rows that change the port",
                list(self.writable_rows.iter().map(ToString::to_string).collect()),
            ),
            ("Certificate File data", certificates.into()),
            (
                "Command values supported",
                list(COMMANDS.iter().map(ToString::to_string).collect()),
            ),
            ("Changes by a peer", decides.into()),
            (
                "Storage",
                "required: an activated change is saved before it takes effect, and a restart \
                 runs it"
                    .into(),
            ),
            (
                "Signing request",
                "built by the device from the key it holds; GENERATE_CSR_FILE is not supported"
                    .into(),
            ),
        ]
    }
}

/// The section in the text rendering: one block for each port.
pub(super) fn text(ports: &[PicsScPort]) -> String {
    let mut out = String::new();
    for port in ports {
        out.push_str(&format!("--- {HEADING}, port {} ---\n", port.instance));
        for (item, value) in port.rows() {
            out.push_str(&format!("  {:<30} {value}\n", format!("{item}:")));
        }
        out.push('\n');
    }
    out
}

/// The section in the Markdown rendering: one table for each port.
pub(super) fn markdown(ports: &[PicsScPort]) -> String {
    let mut out = String::new();
    for port in ports {
        out.push_str(&format!(
            "## {HEADING}, port {}\n\n| Item | Declared |\n|------|----------|\n",
            port.instance
        ));
        for (item, value) in port.rows() {
            out.push_str(&format!("| {item} | {value} |\n"));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
#[path = "sc_port_tests.rs"]
mod tests;
