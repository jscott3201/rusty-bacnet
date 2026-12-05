//! `sc-check --sc-authentication POLICY` (#2872): the three files checked
//! against an authentication policy before they are deployed.
//!
//! Nothing here decides what fits a policy. The files are loaded into the
//! transport's own TLS configuration, under the key-exchange policy the
//! authentication policy needs, and the policy is set on it: what the
//! diagnostic says is that builder's own answer, the one a node or hub
//! started with these files would get.

use bacnet_transport::sc::ScAuthenticationPolicy;
use bacnet_transport::sc_tls::{ScNodeTlsConfig, ScTlsConfigError, ScTlsInput};

use super::Diagnostic;
use crate::args::Cli;

/// The diagnostic's area, which leads its code.
const AREA: &str = "authentication";

fn diagnostic(
    kind: &str,
    severity: &'static str,
    role: Option<&'static str>,
    index: Option<usize>,
    message: String,
) -> Diagnostic {
    Diagnostic {
        code: format!("{AREA}.{kind}"),
        severity,
        role,
        index,
        message,
        area: AREA,
    }
}

/// The files of `cli` against its `--sc-authentication`, or `None` when the
/// flag was not given: the inventory then says nothing about a policy.
pub(super) fn check(cli: &Cli) -> Option<Diagnostic> {
    let policy = cli.sc_authentication?;
    Some(assess(
        policy,
        cli.sc_ca.as_deref(),
        cli.sc_cert.as_deref()?,
        cli.sc_key.as_deref(),
    ))
}

fn assess(
    policy: ScAuthenticationPolicy,
    ca: Option<&std::path::Path>,
    cert: &std::path::Path,
    key: Option<&std::path::Path>,
) -> Diagnostic {
    // The policy covers the trusted CAs and the key as much as the chain,
    // so a check without them would pass files it had not seen.
    let (Some(ca), Some(key)) = (ca, key) else {
        return diagnostic(
            "not_assessed",
            "error",
            None,
            None,
            format!(
                "--sc-authentication {policy} covers the CA file, the certificate chain and the \
                 key: give --sc-ca and --sc-key as well, so all three are checked."
            ),
        );
    };
    let built = ScNodeTlsConfig::from_pem_files(ca, cert, key)
        .and_then(|tls| match policy.required_key_exchange() {
            Some(needed) => tls.with_key_exchange_policy(needed),
            None => Ok(tls),
        })
        .and_then(|tls| tls.with_authentication_policy(policy));
    let with = policy
        .required_key_exchange()
        .map_or_else(String::new, |needed| {
            format!(", which runs with --sc-key-exchange {needed}")
        });
    match built {
        Ok(_) => diagnostic(
            "fits_policy",
            "notice",
            None,
            None,
            format!(
                "Every CA in --sc-ca, every certificate in --sc-cert and the key fit the \
                 {policy} authentication policy{with}. Whether a peer accepts them is its own \
                 check; --connect dials the hub with them."
            ),
        ),
        Err(error @ ScTlsConfigError::AuthenticationPolicy { input, index, .. }) => {
            let (role, index) = match input {
                ScTlsInput::CaBundle => (Some("peer_trust"), Some(index)),
                ScTlsInput::CertificateChain => (Some("identity"), Some(index)),
                _ => (Some("private_key"), None),
            };
            diagnostic(
                "outside_policy",
                "error",
                role,
                index,
                format!(
                    "{}. A node or hub refuses to start with these files under {policy}: \
                     every trusted CA, every certificate of the chain and the key must be of \
                     the policy's algorithms.",
                    sentence(&error)
                ),
            )
        }
        Err(error @ ScTlsConfigError::AuthenticationUnavailable { .. }) => diagnostic(
            "unavailable",
            "error",
            None,
            None,
            format!("{}.", sentence(&error)),
        ),
        Err(error) => diagnostic(
            "not_assessed",
            "error",
            None,
            None,
            format!(
                "The files do not load as a TLS configuration, so they were not checked \
                 against {policy}: {error}."
            ),
        ),
    }
}

/// `error` with its first letter raised, to open a message.
fn sentence(error: &ScTlsConfigError) -> String {
    let text = error.to_string();
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => text,
    }
}

#[cfg(test)]
#[path = "authentication_tests.rs"]
mod tests;
