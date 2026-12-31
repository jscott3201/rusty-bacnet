//! The PICS section for the Command property of a B/IP or B/IPv6 port that
//! takes changes (#3014): from protocol revision 24, the values it carries
//! out. The property rows above list Command as writable; they cannot say
//! which values a write may give it.

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::host::NetworkPorts;
use bacnet_types::enums::NetworkPortCommand;

/// The section's heading in both renderings; each port's block adds its
/// instance.
const HEADING: &str = "BACnet/IP Port Commands (Clause 12.56.14)";

/// The Command values one B/IP or B/IPv6 port carries out (#3014).
/// [`Pics::ip_ports`](super::Pics::ip_ports) has one for each such port with
/// a Command: at protocol revision 24 or later, while its owner puts written
/// changes into effect.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PicsIpPort {
    /// The Network Port object's instance.
    pub instance: u32,
    /// The values it carries out; a write of any other is refused.
    pub commands: Vec<NetworkPortCommand>,
}

/// The B/IP and B/IPv6 ports of `db` with a Command.
pub(super) fn ports(db: &ObjectDatabase) -> Vec<PicsIpPort> {
    db.network_port_commands()
        .into_iter()
        .map(|(oid, commands)| PicsIpPort {
            instance: oid.instance_number(),
            commands: commands.to_vec(),
        })
        .collect()
}

impl PicsIpPort {
    /// The block as rows of item and declared value, in print order.
    fn rows(&self) -> [(&'static str, String); 2] {
        let commands: Vec<_> = self.commands.iter().map(ToString::to_string).collect();
        [
            ("Command values supported", commands.join(", ")),
            ("Other Command values", "refused".to_owned()),
        ]
    }
}

/// The section in the text rendering: one block for each port.
pub(super) fn text(ports: &[PicsIpPort]) -> String {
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
pub(super) fn markdown(ports: &[PicsIpPort]) -> String {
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
#[path = "ip_port_tests.rs"]
mod tests;
