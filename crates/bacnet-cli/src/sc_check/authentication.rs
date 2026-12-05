//! `sc-check --sc-authentication POLICY` (#2872): the three files checked
//! against an authentication policy before they are deployed.
//!
//! Nothing here decides what fits a policy, and nothing here verifies a
//! certificate. Two questions go to the transport's own TLS configuration,
//! loaded from the files:
//!
//! - whether a node or hub would start with them under the policy (the
//!   configuration's builder, which looks at the kind of every key), and
//! - whether a peer that trusts the same CAs and runs the policy would take
//!   the certificate chain (the TLS library's certificate verifiers over
//!   the CA file, with the policy's signature algorithms, handed the chain).
//!
//! The first cannot tell the site's CA from another of the same algorithm,
//! or a sound signature from a damaged one; the second can.

use bacnet_transport::sc::{ScAuthenticationPolicy, ScCertificateRejection};
use bacnet_transport::sc_tls::inspection::{ScInputRole, ScPemInspection};
use bacnet_transport::sc_tls::{
    ScAuthenticationMismatch, ScChainRefusal, ScNodeTlsConfig, ScTlsConfigError, ScTlsInput,
};
use rustls::pki_types::UnixTime;

use super::Diagnostic;
use crate::args::Cli;

/// The diagnostics' area, which leads their codes.
const AREA: &str = "authentication";

/// What the acceptance row does not cover, said on every form of it.
const SCOPE: &str = "This checks the files against each other, at the time of the inventory: \
                     what the real peer trusts, the host name a dialling node matches, \
                     revocation and a peer's chain limit are not part of it.";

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

/// The files of `cli` against its `--sc-authentication`, or nothing when the
/// flag was not given: the inventory then says nothing about a policy.
/// `report` is the inventory of the same files, read for the names of the
/// algorithms it found and for its time, which is the time the chain is
/// verified at.
pub(super) fn check(cli: &Cli, report: &ScPemInspection) -> Vec<Diagnostic> {
    let (Some(policy), Some(cert)) = (cli.sc_authentication, cli.sc_cert.as_deref()) else {
        return Vec::new();
    };
    assess(
        policy,
        cli.sc_ca.as_deref(),
        cert,
        cli.sc_key.as_deref(),
        report,
    )
}

fn assess(
    policy: ScAuthenticationPolicy,
    ca: Option<&std::path::Path>,
    cert: &std::path::Path,
    key: Option<&std::path::Path>,
    report: &ScPemInspection,
) -> Vec<Diagnostic> {
    // The policy covers the trusted CAs and the key as much as the chain,
    // so a check without them would pass files it had not seen.
    let (Some(ca), Some(key)) = (ca, key) else {
        return vec![diagnostic(
            "not_assessed",
            "error",
            None,
            None,
            format!(
                "--sc-authentication {policy} covers the CA file, the certificate chain and the \
                 key: give --sc-ca and --sc-key as well, so all three are checked."
            ),
        )];
    };
    let not_loaded = |error: ScTlsConfigError| {
        vec![diagnostic(
            "not_assessed",
            "error",
            None,
            None,
            format!(
                "The files do not load as a TLS configuration, so they were not checked \
                 against {policy}: {error}."
            ),
        )]
    };
    // Under the default policy, which refuses no kind of key: the files of
    // a site the policy refuses to start with can still be asked about.
    let loaded = match ScNodeTlsConfig::from_pem_files(ca, cert, key) {
        Ok(loaded) => loaded,
        Err(error) => return not_loaded(error),
    };
    let built = match policy.required_key_exchange() {
        Some(needed) => loaded.clone().with_key_exchange_policy(needed),
        None => Ok(loaded.clone()),
    }
    .and_then(|tls| tls.with_authentication_policy(policy));
    let with = policy
        .required_key_exchange()
        .map_or_else(String::new, |needed| {
            format!(", which runs with --sc-key-exchange {needed}")
        });
    let fit = match built {
        Ok(_) => diagnostic(
            "fits_policy",
            "notice",
            None,
            None,
            format!(
                "Every CA in --sc-ca, every certificate in --sc-cert and the key are of the \
                 kinds the {policy} authentication policy takes{with}: a node or hub starts \
                 with these files."
            ),
        ),
        Err(
            error @ ScTlsConfigError::AuthenticationPolicy {
                input,
                index,
                mismatch,
                ..
            },
        ) => {
            let (role, at_index) = match input {
                ScTlsInput::CaBundle => (Some("peer_trust"), Some(index)),
                ScTlsInput::CertificateChain => (Some("identity"), Some(index)),
                _ => (Some("private_key"), None),
            };
            let is = found(report, input, index, mismatch)
                .map_or_else(String::new, |algorithm| format!("; it is {algorithm}"));
            diagnostic(
                "outside_policy",
                "error",
                role,
                at_index,
                format!(
                    "{}{is}. A node or hub refuses to start with these files under {policy}: \
                     every trusted CA, every certificate of the chain and the key must be of \
                     the policy's algorithms.",
                    sentence(&error)
                ),
            )
        }
        // This build cannot run the policy, so it has no verifier to ask.
        Err(error @ ScTlsConfigError::AuthenticationUnavailable { .. }) => {
            return vec![diagnostic(
                "unavailable",
                "error",
                None,
                None,
                format!("{}.", sentence(&error)),
            )];
        }
        Err(error) => return not_loaded(error),
    };
    // The inventory's time; one before 1970 is read as 1970.
    let at = u64::try_from(report.inspected_at_unix).unwrap_or(0);
    let at = UnixTime::since_unix_epoch(std::time::Duration::from_secs(at));
    let starts = fit.severity != "error";
    vec![fit, acceptance(policy, &loaded, at, starts)]
}

/// Whether `found` holds the acceptance row with a verdict of the TLS
/// library on the chain, accepted or not: the certificate path was then
/// assessed against the CA file.
pub(super) fn path_assessed(found: &[Diagnostic]) -> bool {
    found.iter().any(|diagnostic| {
        diagnostic
            .code
            .strip_prefix("authentication.")
            .is_some_and(|kind| kind.starts_with("accepted") || kind == "not_accepted")
    })
}

/// The algorithm the inventory read where the builder found `mismatch`: the
/// certificate's key, or the algorithm it was signed with. `None` when the
/// inventory did not read one, and for the private key, which it never
/// reads.
fn found(
    report: &ScPemInspection,
    input: ScTlsInput,
    index: usize,
    mismatch: ScAuthenticationMismatch,
) -> Option<String> {
    let role = match input {
        ScTlsInput::CaBundle => ScInputRole::PeerTrust,
        ScTlsInput::CertificateChain => ScInputRole::Identity,
        _ => return None,
    };
    let metadata = report
        .certificates
        .iter()
        .find(|cert| cert.role == role && cert.index == index)?
        .metadata
        .as_ref()?;
    let name = match mismatch {
        ScAuthenticationMismatch::PublicKey => metadata.public_key_algorithm().to_string(),
        ScAuthenticationMismatch::Signature => metadata.signature_algorithm().to_string(),
        _ => return None,
    };
    (name != "unknown").then_some(name)
}

/// The acceptance row: the TLS library's verdicts on the chain of `loaded`
/// against its own CA file, with the algorithms of `policy`. `starts` is
/// whether the files fit the policy; when they do not, an accepted chain
/// says so first, since no node or hub runs the policy with them.
fn acceptance(
    policy: ScAuthenticationPolicy,
    loaded: &ScNodeTlsConfig,
    at: UnixTime,
    starts: bool,
) -> Diagnostic {
    let verdicts = match loaded.own_chain_acceptance(policy, at) {
        Ok(verdicts) => verdicts,
        Err(error) => {
            return diagnostic(
                "not_assessed",
                "error",
                None,
                None,
                format!(
                    "The TLS library built no certificate verifier over --sc-ca, so the chain \
                     was not verified under {policy}: {error}."
                ),
            );
        }
    };
    const CLIENT: &str = "as a client certificate (a node that dials a hub or a peer)";
    const SERVER: &str = "as a server certificate (a hub, or a node's direct listener)";
    let outside = if starts {
        String::new()
    } else {
        format!(
            "These files are outside {policy} (authentication.outside_policy), so no node or \
             hub starts with them under it; the chain by itself does verify. "
        )
    };
    let verified = format!(
        "{outside}The TLS library, with the signature algorithms of {policy}, verified the \
         chain in --sc-cert up to a CA in --sc-ca"
    );
    let one_role = |kind, taken: &str, other: &str, refused| {
        diagnostic(
            kind,
            "notice",
            Some("identity"),
            None,
            format!(
                "{verified}, {taken}. It is not accepted {other}: {}. {SCOPE}",
                reason(refused, policy)
            ),
        )
    };
    match (verdicts.as_client, verdicts.as_server) {
        (Ok(()), Ok(())) => diagnostic(
            "accepted",
            "notice",
            Some("identity"),
            None,
            format!("{verified}, {CLIENT} and {SERVER}. {SCOPE}"),
        ),
        (Ok(()), Err(refused)) => one_role("accepted_as_client", CLIENT, SERVER, refused),
        (Err(refused), Ok(())) => one_role("accepted_as_server", SERVER, CLIENT, refused),
        (Err(client), Err(server)) => {
            let why = if client == server {
                reason(client, policy)
            } else {
                format!(
                    "{CLIENT}, {}; {SERVER}, {}",
                    reason(client, policy),
                    reason(server, policy)
                )
            };
            diagnostic(
                "not_accepted",
                "error",
                Some("identity"),
                None,
                format!(
                    "A peer that trusts the CAs in --sc-ca and runs {policy} refuses the chain \
                     in --sc-cert: {why}. This is the TLS library's own verdict on the files."
                ),
            )
        }
    }
}

/// The library's refusal in plain words, to follow a colon.
fn reason(refused: ScChainRefusal, policy: ScAuthenticationPolicy) -> String {
    use ScCertificateRejection as R;
    let ScChainRefusal::Certificate(refused) = refused else {
        return format!(
            "every signature in it verifies, but the leaf's key signs the handshake with no \
             scheme {policy} takes"
        );
    };
    match refused {
        R::UnknownIssuer => "no CA in --sc-ca issued it (it comes from another CA or the \
                             site's earlier one, or --sc-cert lacks an intermediate)"
            .into(),
        R::BadSignature => "a signature in it does not verify (a certificate names its issuer \
                            but was not signed with that issuer's key, or the file is damaged)"
            .into(),
        R::UnsupportedSignatureAlgorithm => {
            format!("a certificate in it is signed with an algorithm {policy} does not verify")
        }
        R::Expired { .. } => "a certificate in it is past its not-after date".into(),
        R::NotYetValid { .. } => "a certificate in it is before its not-before date".into(),
        R::WrongPurpose => "the leaf's extended key usage does not allow that role".into(),
        _ => "the TLS library refused it without a reason this command names".into(),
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
