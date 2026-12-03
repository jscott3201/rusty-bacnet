//! The PICS section for BACnet/SC's TLS (#2871): what the device supports
//! beyond the TLS profile every BACnet/SC implementation has (Annex AB.7.4
//! as addendum cd to 135-2020 rewrites it; the PICS items are that
//! addendum's change to Annex A).
//!
//! Every list is printed from an [`ScTlsAlgorithms`], which the transport
//! reads back from a built TLS configuration, by the transport's own names.
//! There is no list of algorithms in this file, so the section cannot say
//! something the configuration does not do.

use std::fmt::Display;

use bacnet_transport::sc::{ScKeyExchangePolicy, ScTlsAlgorithms};

/// The section's heading in both renderings.
pub(super) const HEADING: &str = "BACnet/SC TLS (Annex AB.7.4)";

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

/// The section as rows of item and declared value, in print order.
pub(super) fn rows(tls: &ScTlsAlgorithms) -> Vec<(&'static str, String)> {
    let beyond = tls.beyond_required_profile();
    let profile = if tls.covers_required_profile() {
        "supported"
    } else {
        "not offered in this configuration"
    };
    vec![
        ("Required TLS 1.3 profile", profile.into()),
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
        ("Generates its own keys and signing requests", "no".into()),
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

/// The section in the text rendering.
pub(super) fn text(tls: &ScTlsAlgorithms) -> String {
    let mut out = format!("--- {HEADING} ---\n");
    for (item, declared) in rows(tls) {
        out.push_str(&format!("  {:<45} {declared}\n", format!("{item}:")));
    }
    if let Some(note) = note(tls) {
        out.push_str(&format!("  {note}\n"));
    }
    out.push('\n');
    out
}

/// The section in the Markdown rendering.
pub(super) fn markdown(tls: &ScTlsAlgorithms) -> String {
    let mut out = format!("## {HEADING}\n\n| Item | Declared |\n|------|----------|\n");
    for (item, declared) in rows(tls) {
        out.push_str(&format!("| {item} | {declared} |\n"));
    }
    out.push('\n');
    if let Some(note) = note(tls) {
        out.push_str(&format!("{note}\n\n"));
    }
    out
}

#[cfg(all(test, feature = "sc-tls"))]
#[path = "sc_tls_tests.rs"]
mod tests;
