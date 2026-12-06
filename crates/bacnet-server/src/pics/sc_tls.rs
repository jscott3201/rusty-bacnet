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

use bacnet_transport::sc::{
    ScAuthenticationPolicy, ScHubCheck, ScHubNameCheck, ScKeyExchangePolicy, ScSignatureScheme,
    ScTlsAlgorithms, ScTlsAlgorithmsPart,
};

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
    /// Whether any role is declared. A declared role is a BACnet/SC link
    /// of the device, whatever its list of data links says.
    pub fn declares_a_role(&self) -> bool {
        self.node.is_some() || self.hub.is_some()
    }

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

impl PicsScTlsMismatch {
    /// Each part of the node declaration that differs from what the server
    /// runs, in words: the whole value is compared, so two declarations
    /// under one policy can still differ (in the signing scheme, when one
    /// was read without the server's key).
    pub fn differences(&self) -> Vec<String> {
        let (given, running) = (self.given(), self.running());
        worded(&given.differing_parts(running), given, running)
    }
}

/// `parts` in words. A mismatch with no part named (a part this wording
/// does not know yet) still says that something differs.
fn worded(
    parts: &[ScTlsAlgorithmsPart],
    given: &ScTlsAlgorithms,
    running: &ScTlsAlgorithms,
) -> Vec<String> {
    use ScTlsAlgorithmsPart as Part;
    let name = |scheme: Option<ScSignatureScheme>| {
        scheme.map_or_else(|| "none: read without a key".into(), |s| s.to_string())
    };
    let mut differences: Vec<String> = parts
        .iter()
        .filter_map(|part| match part {
            Part::KeyExchangePolicy => Some(format!(
                "the key-exchange policy (declared {}, running {})",
                given.key_exchange_policy(),
                running.key_exchange_policy()
            )),
            Part::AuthenticationPolicy => Some(format!(
                "the authentication policy (declared {}, running {})",
                given.authentication_policy(),
                running.authentication_policy()
            )),
            Part::Versions => Some("the TLS versions".into()),
            Part::CipherSuites => Some("the cipher suites".into()),
            Part::KeyExchanges => Some("the key-exchange groups".into()),
            Part::Verifies => Some("the signature schemes verified".into()),
            Part::SignsWith => Some(format!(
                "the signing scheme (declared {}, running {})",
                name(given.signs_with()),
                name(running.signs_with())
            )),
            Part::HubCheck => Some(format!(
                "the hub check (declared {}, running {})",
                hub_check(given.hub_check()),
                hub_check(running.hub_check())
            )),
            _ => None,
        })
        .collect();
    if differences.len() < parts.len() || differences.is_empty() {
        differences.push("other settings".into());
    }
    differences
}

/// A hub check in a mismatch's words: `name check off, 2 key pins`.
fn hub_check(check: Option<ScHubCheck>) -> String {
    check.map_or_else(
        || "none".into(),
        |check| {
            format!(
                "name check {}, {}",
                check.name_check(),
                pins(check.key_pins())
            )
        },
    )
}

/// `no key pins`, `1 key pin`, `3 key pins`.
fn pins(count: usize) -> String {
    match count {
        0 => "no key pins".into(),
        1 => "1 key pin".into(),
        n => format!("{n} key pins"),
    }
}

impl fmt::Display for PicsScTlsMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the PICS configuration's BACnet/SC TLS declaration for the node role differs from \
             the configuration this server runs; they differ in: {}; leave the node declaration \
             out and the server declares its own",
            self.differences().join(", ")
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
    let mut rows = vec![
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
    ];
    // Read without a key, the line above has already said that the signing
    // scheme depends on the key: it is not said twice.
    if let Some(scheme) = tls.signs_with() {
        rows.push(("Signature scheme signed with", scheme.to_string()));
    }
    rows.extend([
        ("Additional key exchanges", list(&beyond.key_exchanges)),
        ("Additional TLS versions", list(&beyond.versions)),
        (
            "Generates its own keys and signing requests",
            yes_no(generates_own_keys).into(),
        ),
        ("Key-exchange policy", tls.key_exchange_policy().to_string()),
        (
            "Authentication policy",
            tls.authentication_policy().to_string(),
        ),
    ]);
    // A node's hub dials (#2855). The count of key pins, never their values.
    if let Some(check) = tls.hub_check() {
        rows.extend([
            (
                "Hub host-name check",
                hub_name_check(check.name_check()).into(),
            ),
            ("Hub key pins", check.key_pins().to_string()),
        ]);
    }
    rows
}

/// The host-name check as declared. On is this stack's default and an
/// addition to Annex AB.7.4, which leaves the hub's name unchecked; it does
/// not depend on the claimed protocol revision.
fn hub_name_check(check: ScHubNameCheck) -> &'static str {
    match check {
        ScHubNameCheck::Off => "off",
        _ => "on (an addition to Annex AB.7.4)",
    }
}

/// The sentence a hub name check turned off adds: what it then accepts.
pub(super) fn hub_note(tls: &ScTlsAlgorithms) -> Option<&'static str> {
    let check = tls.hub_check()?;
    if check.name_check() != ScHubNameCheck::Off {
        return None;
    }
    Some(if check.key_pins() == 0 {
        "The hub host-name check is off and no hub key is pinned: a hub certificate from a \
         trusted CA is accepted whatever host it names."
    } else {
        "The hub host-name check is off: a hub certificate from a trusted CA is accepted \
         whatever host it names, when its key matches one of the hub key pins."
    })
}

/// Printed under a block of the default authentication policy that lists
/// an ML-DSA scheme as verified. A PICS is read on its own, and that list
/// alone would read as a statement about post-quantum authentication, which
/// a configuration that also verifies classical signatures does not make.
pub(super) const ML_DSA_NOTE: &str = "The ML-DSA schemes are listed because the TLS library in this build can verify \
     ML-DSA signatures and certificates. This configuration verifies classical signatures \
     as well and accepts a peer with either kind of certificate, so the list is not a \
     statement of post-quantum authentication.";

/// Printed under a block of the `ml-dsa-required` authentication policy
/// (#2872): what the device runs, and that it is outside the required
/// profile.
pub(super) const ML_DSA_ONLY_NOTE: &str = "This configuration runs the ml-dsa-required authentication policy: it verifies ML-DSA-65 \
     and ML-DSA-87 signatures alone, in certificates and in the handshake, its own \
     certificate chain and key are of those algorithms, and it refuses a peer whose \
     certificate is of any other. It is outside the required profile, whose one signature \
     scheme it neither offers nor verifies.";

/// The sentence on ML-DSA for a configuration under `policy` that verifies
/// `verified`: [`ML_DSA_ONLY_NOTE`] under `ml-dsa-required`, and under the
/// default [`ML_DSA_NOTE`] when the list holds an ML-DSA scheme, and only
/// then.
pub(super) fn ml_dsa_note(
    policy: ScAuthenticationPolicy,
    verified: &[ScSignatureScheme],
) -> Option<&'static str> {
    match policy {
        ScAuthenticationPolicy::MlDsaRequired => Some(ML_DSA_ONLY_NOTE),
        _ => verified
            .iter()
            .any(|scheme| scheme.post_quantum())
            .then_some(ML_DSA_NOTE),
    }
}

/// The sentences under one role's block: what a policy other than the
/// default changes, what a hub name check turned off accepts, then the note
/// on ML-DSA.
pub(super) fn notes(tls: &ScTlsAlgorithms) -> Vec<&'static str> {
    note(tls)
        .into_iter()
        .chain(hub_note(tls))
        .chain(ml_dsa_note(tls.authentication_policy(), tls.verifies()))
        .collect()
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
        for note in notes(tls) {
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
        for note in notes(tls) {
            out.push_str(&format!("{note}\n\n"));
        }
    }
    out
}

#[cfg(all(test, feature = "sc-tls"))]
#[path = "sc_tls_tests.rs"]
mod tests;
