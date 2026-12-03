//! The PICS section for BACnet/SC's TLS (#2871): what the device supports
//! beyond the TLS profile every BACnet/SC implementation has (Annex AB.7.4
//! as addendum cd to 135-2020 rewrites it; the PICS items are that
//! addendum's change to Annex A).
//!
//! Every list is printed from an [`ScTlsAlgorithms`], which the transport
//! reads back from a built TLS configuration, by the transport's own names.
//! There is no list of algorithms in this file, so the section cannot say
//! something the configuration does not do.

use std::fmt::{self, Display};

use bacnet_transport::sc::{ScKeyExchangePolicy, ScTlsAlgorithms};

/// The section's heading in both renderings; each role's block adds its
/// label.
pub(super) const HEADING: &str = "BACnet/SC TLS (Annex AB.7.4)";

/// What a device's BACnet/SC TLS configurations can negotiate, by role
/// (#2871). A device that is a node and a hub has two TLS configurations,
/// which may run different key-exchange policies, so each role that exists
/// is declared on its own; a role left `None` prints nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PicsScTls {
    /// The node role: the configuration the device dials its hub and its
    /// direct connections with, and accepts direct connections with. From
    /// `ScNodeTlsConfig::algorithms`.
    ///
    /// [`BACnetServer::generate_pics`](crate::server::BACnetServer::generate_pics)
    /// on a server that runs over BACnet/SC declares the server's own
    /// configuration here, and refuses a value given here that differs from
    /// it. Set this only for a PICS made without such a server.
    pub node: Option<ScTlsAlgorithms>,
    /// The hub role: the configuration the device's hub function accepts
    /// its clients with. From `ScHubTlsConfig::algorithms`. A server does
    /// not run the hub function itself, so this is always the caller's.
    pub hub: Option<ScTlsAlgorithms>,
    /// Whether the product generates its own key pairs and certificate
    /// signing requests. This stack does neither: it is given keys and
    /// certificates. Set it when the application around the stack does.
    pub generates_own_keys: bool,
}

impl PicsScTls {
    /// The roles that are declared, with their labels, in print order.
    fn roles(&self) -> impl Iterator<Item = (&'static str, &ScTlsAlgorithms)> {
        [("node", &self.node), ("hub", &self.hub)]
            .into_iter()
            .filter_map(|(role, tls)| Some((role, tls.as_ref()?)))
    }

    /// Declare `running`, the node configuration a server over BACnet/SC
    /// runs, as the node role. A different node declaration already here is
    /// refused: the PICS of a running server says what that server does.
    pub(crate) fn declare_running_node(
        &mut self,
        running: &ScTlsAlgorithms,
    ) -> Result<(), PicsScTlsMismatch> {
        match &self.node {
            Some(given) if given != running => Err(PicsScTlsMismatch(Box::new((
                given.clone(),
                running.clone(),
            )))),
            _ => {
                self.node = Some(running.clone());
                Ok(())
            }
        }
    }
}

/// A PICS was asked of a server running over BACnet/SC with a node TLS
/// declaration ([`PicsScTls::node`]) that differs from the configuration
/// the server runs. Leave the declaration out: the server fills in its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PicsScTlsMismatch(Box<(ScTlsAlgorithms, ScTlsAlgorithms)>);

impl PicsScTlsMismatch {
    /// The declaration the caller gave.
    pub fn given(&self) -> &ScTlsAlgorithms {
        &self.0.0
    }

    /// What the server's own configuration can negotiate.
    pub fn running(&self) -> &ScTlsAlgorithms {
        &self.0.1
    }
}

impl fmt::Display for PicsScTlsMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the PICS configuration declares a BACnet/SC node TLS configuration (key-exchange \
             policy {}) that differs from the one this server runs (key-exchange policy {}); \
             leave the node declaration out and the server declares its own",
            self.given().key_exchange_policy(),
            self.running().key_exchange_policy()
        )
    }
}

impl std::error::Error for PicsScTlsMismatch {}

/// Printed for the signing scheme when the declaration was read without a
/// key, as a sample is.
pub(super) const SIGNS_WITH_UNKNOWN: &str = "depends on the operational certificate's key";

fn list<T: Display>(items: &[T]) -> String {
    if items.is_empty() {
        return "none".into();
    }
    let names: Vec<String> = items.iter().map(ToString::to_string).collect();
    names.join(", ")
}

/// Whether this end's key signs with the scheme of the required profile:
/// a peer that has that profile alone can verify no other.
fn signs_required(tls: &ScTlsAlgorithms) -> String {
    match (tls.signs_with_required_scheme(), tls.signs_with()) {
        (Some(true), _) => "yes".into(),
        (Some(false), Some(scheme)) => format!("no (signs with {scheme})"),
        _ => SIGNS_WITH_UNKNOWN.into(),
    }
}

/// One role's block as rows of item and declared value, in print order.
/// Offering and verifying the required profile is one row and signing with
/// its scheme another, because the first follows from the TLS library and
/// the policy and the second from this end's own key.
pub(super) fn rows(tls: &ScTlsAlgorithms, generates_own_keys: bool) -> Vec<(&'static str, String)> {
    let beyond = tls.beyond_required_profile();
    let offered = if tls.offers_and_verifies_required_profile() {
        "yes"
    } else {
        "no: not offered in this configuration"
    };
    let yes_no = |value: bool| if value { "yes" } else { "no" };
    vec![
        ("Required profile offered and verified", offered.into()),
        (
            "Signs with the required profile's scheme",
            signs_required(tls),
        ),
        ("Additional cipher suites", list(&beyond.cipher_suites)),
        (
            "Additional signature schemes verified",
            list(&beyond.signatures),
        ),
        (
            "Verified in certificates only",
            list(&beyond.certificate_signatures),
        ),
        (
            "Signature scheme signed with",
            tls.signs_with()
                .map_or_else(|| SIGNS_WITH_UNKNOWN.into(), |scheme| scheme.to_string()),
        ),
        ("Additional key exchanges", list(&beyond.key_exchanges)),
        ("Additional TLS versions", list(&beyond.versions)),
        (
            "Generates its own keys and signing requests",
            yes_no(generates_own_keys).into(),
        ),
        ("Key-exchange policy", tls.key_exchange_policy().to_string()),
    ]
}

/// The sentence a policy other than the default adds, in plain words.
pub(super) fn note(tls: &ScTlsAlgorithms) -> Option<&'static str> {
    match tls.key_exchange_policy() {
        ScKeyExchangePolicy::PreferHybrid => None,
        ScKeyExchangePolicy::ClassicalOnly => {
            Some("Hybrid post-quantum key exchange is turned off in this configuration.")
        }
        ScKeyExchangePolicy::HybridRequired => Some(
            "This configuration does not offer secp256r1 on its own, so it is outside the \
             required profile: peers without a hybrid key exchange are refused.",
        ),
        // A policy added later: the guard test fails until it has a sentence.
        _ => None,
    }
}

/// The section in the text rendering: one block for each declared role.
pub(super) fn text(declared: &PicsScTls) -> String {
    let mut out = String::new();
    for (role, tls) in declared.roles() {
        out.push_str(&format!("--- {HEADING}, {role} ---\n"));
        for (item, value) in rows(tls, declared.generates_own_keys) {
            out.push_str(&format!("  {:<45} {value}\n", format!("{item}:")));
        }
        if let Some(note) = note(tls) {
            out.push_str(&format!("  {note}\n"));
        }
        out.push('\n');
    }
    out
}

/// The section in the Markdown rendering: one table for each declared role.
pub(super) fn markdown(declared: &PicsScTls) -> String {
    let mut out = String::new();
    for (role, tls) in declared.roles() {
        out.push_str(&format!(
            "## {HEADING}, {role}\n\n| Item | Declared |\n|------|----------|\n"
        ));
        for (item, value) in rows(tls, declared.generates_own_keys) {
            out.push_str(&format!("| {item} | {value} |\n"));
        }
        out.push('\n');
        if let Some(note) = note(tls) {
            out.push_str(&format!("{note}\n\n"));
        }
    }
    out
}

#[cfg(all(test, feature = "sc-tls"))]
#[path = "sc_tls_tests.rs"]
mod tests;
