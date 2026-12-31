//! TLS configuration helpers for Python bindings: the native PEM
//! constructors (#2600), with their errors as the bindings report them.

use bacnet_transport::sc::{
    ScAuthenticationPolicy, ScHubKeyPins, ScHubNameCheck, ScKeyExchangePolicy, ScKeyPin,
    ScPeerChainLimit,
};
use bacnet_transport::sc_hub::ScHubTlsConfig;
use bacnet_transport::sc_tls::ScNodeTlsConfig;
use bacnet_types::error::Error;
use pyo3::PyResult;

/// The TLS settings a Python class applies beside its credentials: the
/// key-exchange policy (#2871), the authentication policy (#2872) and the
/// peer chain limit (#2891). The default is the transport's default for
/// each.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScTlsSettings {
    pub key_exchange: ScKeyExchangePolicy,
    pub authentication: ScAuthenticationPolicy,
    pub peer_chain_limit: ScPeerChainLimit,
}

/// A node's TLS settings: the shared ones, and how its hub dials check the
/// hub (#2855). `ScHub` takes none of the hub dial's: a hub dials no hub.
#[derive(Clone, Debug, Default)]
pub struct ScNodeTlsSettings {
    pub tls: ScTlsSettings,
    pub hub_name_check: ScHubNameCheck,
    pub hub_key_pins: ScHubKeyPins,
}

/// Load Python hub credentials into the constrained native TLS policy: the
/// CA bundle first, then the hub's chain and key.
pub fn build_server_tls_config(
    cert_path: &str,
    key_path: &str,
    ca_cert_path: &str,
    settings: ScTlsSettings,
) -> Result<ScHubTlsConfig, Error> {
    Ok(
        ScHubTlsConfig::from_pem_files(ca_cert_path, cert_path, key_path)
            .and_then(|tls| tls.with_key_exchange_policy(settings.key_exchange))
            // After the key exchange, which this policy is checked against.
            .and_then(|tls| tls.with_authentication_policy(settings.authentication))
            .and_then(|tls| tls.with_peer_chain_limit(settings.peer_chain_limit))?,
    )
}

/// The `hub_name_check` keyword of a BACnet/SC link (#2855): `"required"`
/// or `"off"`. Anything else is a `ValueError` naming both.
pub fn hub_name_check_arg(name: &str) -> PyResult<ScHubNameCheck> {
    name.parse().map_err(|_| {
        pyo3::exceptions::PyValueError::new_err(format!(
            "hub_name_check must be 'required' or 'off', got {name:?}"
        ))
    })
}

/// The `hub_key_pins` keyword of a BACnet/SC link (#2855):
/// each `spki-sha256:` and 64 hex digits, up to 8, none twice. A pin that
/// does not parse, a ninth pin or a repeated one is a `ValueError`.
pub fn hub_key_pins_arg(pins: Vec<String>) -> PyResult<ScHubKeyPins> {
    let parsed = pins
        .iter()
        .enumerate()
        .map(|(index, pin)| {
            pin.parse::<ScKeyPin>().map_err(|error| {
                pyo3::exceptions::PyValueError::new_err(format!(
                    "hub_key_pins[{index}]: {error}, got {pin:?}"
                ))
            })
        })
        .collect::<PyResult<Vec<_>>>()?;
    ScHubKeyPins::new(parsed)
        .map_err(|error| pyo3::exceptions::PyValueError::new_err(format!("hub_key_pins: {error}")))
}

/// The `peer_chain_limit` keyword of `ScHub` and of a BACnet/SC link
/// (#2891): how many certificates a peer may present, in the transport's own
/// range (1 to 16), whose refusal is the `ValueError`.
pub fn peer_chain_limit_arg(count: usize) -> PyResult<ScPeerChainLimit> {
    ScPeerChainLimit::new(count)
        .map_err(|error| pyo3::exceptions::PyValueError::new_err(error.to_string()))
}

/// The `key_exchange` keyword of `ScHub` and of a BACnet/SC link (#2871):
/// one of the transport's three policy names. Anything else is a
/// `ValueError` naming them, at construction and before any I/O.
pub fn key_exchange_arg(name: &str) -> PyResult<ScKeyExchangePolicy> {
    name.parse().map_err(|_| {
        let names: Vec<String> = ScKeyExchangePolicy::ALL
            .iter()
            .map(|policy| format!("'{policy}'"))
            .collect();
        pyo3::exceptions::PyValueError::new_err(format!(
            "key_exchange must be one of {}, got {name:?}",
            names.join(", ")
        ))
    })
}

/// The `authentication` keyword of `ScHub` and of a BACnet/SC link (#2872):
/// one of the transport's two policy names, and a policy that may be set
/// beside the key-exchange policy given with it, by the transport's own
/// rule. Anything else is a `ValueError` at construction and before any
/// I/O, naming the two keywords; the TLS configuration refuses the pairing
/// again when it is built.
pub fn authentication_arg(
    name: &str,
    key_exchange: ScKeyExchangePolicy,
) -> PyResult<ScAuthenticationPolicy> {
    let policy: ScAuthenticationPolicy = name.parse().map_err(|_| {
        let names: Vec<String> = ScAuthenticationPolicy::ALL
            .iter()
            .map(|policy| format!("'{policy}'"))
            .collect();
        pyo3::exceptions::PyValueError::new_err(format!(
            "authentication must be one of {}, got {name:?}",
            names.join(", ")
        ))
    })?;
    match bacnet_ops::sc_report::authentication_needs(policy, key_exchange) {
        Some(needed) => Err(pyo3::exceptions::PyValueError::new_err(format!(
            "authentication='{policy}' needs key_exchange='{needed}', got \
             key_exchange='{key_exchange}'"
        ))),
        None => Ok(policy),
    }
}

/// Build a TLS 1.3 client config using only explicit site trust and
/// credentials: the CA bundle is read and checked before the identity files.
pub fn build_client_tls_config(
    ca_cert_path: &str,
    client_cert_path: &str,
    client_key_path: &str,
    settings: &ScNodeTlsSettings,
) -> Result<ScNodeTlsConfig, Error> {
    Ok(
        ScNodeTlsConfig::from_pem_files(ca_cert_path, client_cert_path, client_key_path)
            .and_then(|tls| tls.with_key_exchange_policy(settings.tls.key_exchange))
            // After the key exchange, which this policy is checked against.
            .and_then(|tls| tls.with_authentication_policy(settings.tls.authentication))
            .and_then(|tls| tls.with_peer_chain_limit(settings.tls.peer_chain_limit))
            .and_then(|tls| tls.with_hub_name_check(settings.hub_name_check))
            .and_then(|tls| tls.with_hub_key_pins(settings.hub_key_pins.clone()))?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The CA file is checked block by block, before the identity files
    /// are read: the first fault in it is the one reported.
    #[test]
    fn node_ca_faults_precede_identity_file_reads_in_file_order() {
        struct Temp(std::path::PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let path = Temp(
            std::env::temp_dir().join(format!("sc-python-ca-order-{}.pem", std::process::id())),
        );
        let bad_der = "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n";
        let bad_pem = "-----BEGIN CERTIFICATE-----\n!\n-----END CERTIFICATE-----\n";
        for (contents, expected) in [
            (
                format!("{bad_der}{bad_pem}"),
                "certificate 0 of the CA bundle can't be used",
            ),
            (
                format!("{bad_pem}{bad_der}"),
                "the CA bundle is not valid PEM",
            ),
            (
                bad_der.to_owned(),
                "certificate 0 of the CA bundle can't be used",
            ),
        ] {
            std::fs::write(&path.0, contents).unwrap();
            let error = build_client_tls_config(
                path.0.to_str().unwrap(),
                "missing-identity.pem",
                "missing-key.pem",
                &ScNodeTlsSettings::default(),
            )
            .err()
            .unwrap()
            .to_string();
            assert!(error.contains(expected), "{error}");
        }
    }
}
