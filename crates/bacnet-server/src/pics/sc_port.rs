//! The PICS section for a BACnet/SC port a peer can change (#2852, design
//! note §8): from protocol revision 24, what of the port a write may name,
//! the Command values it takes, who decides, where an activated change is
//! kept, and that a port lending its hub takes no certificates. A server
//! that puts no change into effect says so, and why, and lists nothing a
//! peer could change.
//!
//! The property rows above say what each row of the Network Port object
//! allows; they cannot say any of this, and a peer's write that a local
//! rule refuses has to be declared where a reader of the PICS finds it.

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::host::ScPortStartup;
use bacnet_types::enums::{NetworkPortCommand, PropertyIdentifier};
use bacnet_types::protocol_revision::ProtocolRevision;

use crate::sc_port_change::ScPortActivation;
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
    /// Whether the server puts changes to the port into effect, as its
    /// start decided. `None` in a PICS made without a running server, which
    /// can't say: the start of one decides it.
    pub activation: Option<ScPortActivation>,
    /// The rows whose writes change the port: Command and each
    /// direct-connect setting its link was built for. Empty unless the
    /// server puts changes into effect.
    pub writable_rows: Vec<PropertyIdentifier>,
    /// Whether the port lends a hub function, whose certificates the
    /// application changes itself: every write to the port's certificate
    /// Files is refused then, although each reads Read_Only FALSE.
    pub lends_hub: bool,
    /// Whether a policy is asked about each change: one is installed that
    /// decides them
    /// ([`ServerPolicy::decides_sc_port_changes`](crate::ServerPolicy::decides_sc_port_changes))
    /// and no [`MutationPolicy`](crate::mutation::MutationPolicy) refuses
    /// the write before it. Otherwise the server refuses them all.
    pub asks_policy: bool,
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

/// The BACnet/SC ports of `db` that claim revision 24 or later, whose
/// server, if one runs, decided `activation` at its start.
pub(super) fn ports(
    db: &ObjectDatabase,
    config: &ServerConfig,
    activation: Option<&ScPortActivation>,
) -> Vec<PicsScPort> {
    let activates = activation.is_some_and(ScPortActivation::activates);
    db.sc_ports_at_start()
        .into_iter()
        .filter(|port| port.claimed >= ProtocolRevision::R24)
        .map(|port| {
            let rows = db.get(&port.port).map(|object| object.property_metadata());
            let writable = |row: &PropertyIdentifier| {
                activates
                    && (rows.iter().flat_map(|rows| rows.iter())).any(|at| {
                        at.property_identifier == *row && at.write_capability.is_writable()
                    })
            };
            let writable_rows = CHANGE_ROWS.into_iter().filter(writable).collect();
            PicsScPort {
                instance: port.port.instance_number(),
                activation: activation.cloned(),
                writable_rows,
                lends_hub: port.profile.lends_hub(),
                asks_policy: config.sc_port_change_decider().is_some(),
            }
        })
        .collect()
}

impl PicsScPort {
    /// Why no change by a peer goes into effect, and what that makes of the
    /// port's storage; `None` when one can. Never what the storage said,
    /// which may name a path of the device's: [`activation`](Self::activation)
    /// has it for the application.
    fn off(&self) -> Option<(&'static str, &'static str)> {
        let required = "required: without it the device does not start at this revision";
        Some(match &self.activation {
            Some(ScPortActivation::Activates) => return None,
            Some(ScPortActivation::StorageRefused { .. }) => (
                "none take effect: the device could not save to the port's storage when it \
                 started, so a change would not outlast a restart",
                "refused a save when the device started, so nothing a peer changes is kept",
            ),
            Some(ScPortActivation::NotConfigured) => (
                "none take effect: the device has no storage for the port's certificates or \
                 does not carry out ReinitializeDevice",
                required,
            ),
            // At this revision a start refuses a link that takes no changes,
            // so what leaves a running server here is the ports' lease.
            Some(ScPortActivation::NoPortTakesChanges) => (
                "none take effect: another server holds the BACnet/SC ports of the device's \
                 database",
                required,
            ),
            None => (
                "not stated: the start of the device's server decides whether any take effect",
                required,
            ),
        })
    }

    /// The block as rows of item and declared value, in print order.
    fn rows(&self) -> [(&'static str, String); 6] {
        let list = |names: Vec<String>| match names.is_empty() {
            true => "none".to_owned(),
            false => names.join(", "),
        };
        let off = self.off();
        let certificates = match (off, self.lends_hub) {
            (Some(_), _) => "read-only",
            (None, true) => {
                "refused by a local rule: the port lends its hub function, whose certificates \
                 change through the device's own configuration"
            }
            (None, false) => "writable; a change waits for ReinitializeDevice ACTIVATE_CHANGES",
        };
        let commands: &[NetworkPortCommand] = match off {
            Some(_) => &[],
            None => &COMMANDS,
        };
        let decides = match (off, self.asks_policy) {
            (Some((why, _)), _) => why,
            (None, true) => {
                "the device's policy, asked about each one; what it does not allow is refused"
            }
            (None, false) => {
                "none allowed: the device has no policy that could allow one, and the default \
                 refuses them all"
            }
        };
        let storage = off.map_or(
            "required: an activated change is saved before it takes effect, and a restart runs it",
            |(_, storage)| storage,
        );
        [
            (
                "Rows that change the port",
                list(self.writable_rows.iter().map(ToString::to_string).collect()),
            ),
            ("Certificate File data", certificates.into()),
            (
                "Command values supported",
                list(commands.iter().map(ToString::to_string).collect()),
            ),
            ("Changes by a peer", decides.into()),
            ("Storage", storage.into()),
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
