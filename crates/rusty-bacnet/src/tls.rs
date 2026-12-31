//! TLS configuration helpers for Python bindings: the native PEM
//! constructors (#2600), with their errors as the bindings report them.

use bacnet_transport::sc::{
    ScAuthenticationPolicy, ScHubKeyPins, ScHubNameCheck, ScKeyExchangePolicy, ScKeyPin,
    ScPeerChainLimit,
};
use bacnet_transport::sc_hub::ScHubTlsConfig;
use bacnet_transport::sc_tls::ScNodeTlsConfig;
use bacnet_types::error::{Error, Refusal};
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

/// The node's TLS keywords as given, before they are checked.
#[derive(Default)]
pub struct ScNodeTlsArgs<'a> {
    pub key_exchange: Option<&'a str>,
    pub authentication: Option<&'a str>,
    pub peer_chain_limit: Option<usize>,
    pub hub_name_check: Option<&'a str>,
    pub hub_key_pins: Option<Vec<String>>,
}

/// The `sc_key_exchange`, `sc_authentication`, `sc_peer_chain_limit`,
/// `sc_hub_name_check` and `sc_hub_key_pins` keywords of a class that also
/// runs other transports (`BACnetClient`, `BACnetServer`; #2871, #2872,
/// #2891, #2855). `None`, the
/// default of each, is the transport's default. A value is checked as the
/// `*_arg` functions here check it, and any value given with a transport
/// that is not BACnet/SC is a `ValueError`, the default's included, as the
/// other SC-only keywords are: a setting must not be accepted and then do
/// nothing.
pub fn sc_tls_settings_arg(
    transport: &str,
    args: ScNodeTlsArgs<'_>,
) -> PyResult<ScNodeTlsSettings> {
    let mut settings = ScNodeTlsSettings::default();
    if let Some(name) = args.key_exchange {
        settings.tls.key_exchange = key_exchange_arg("sc_key_exchange", name)?;
        sc_only(transport, "sc_key_exchange")?;
    }
    if let Some(name) = args.authentication {
        settings.tls.authentication = authentication_arg(
            ("sc_authentication", name),
            ("sc_key_exchange", settings.tls.key_exchange),
        )?;
        sc_only(transport, "sc_authentication")?;
    }
    if let Some(count) = args.peer_chain_limit {
        settings.tls.peer_chain_limit = peer_chain_limit_arg(count)?;
        sc_only(transport, "sc_peer_chain_limit")?;
    }
    if let Some(name) = args.hub_name_check {
        settings.hub_name_check = hub_name_check_arg("sc_hub_name_check", name)?;
        sc_only(transport, "sc_hub_name_check")?;
    }
    if let Some(pins) = args.hub_key_pins {
        settings.hub_key_pins = hub_key_pins_arg("sc_hub_key_pins", pins)?;
        sc_only(transport, "sc_hub_key_pins")?;
    }
    Ok(settings)
}

/// The hub-name-check keyword (#2855), `keyword` as the class spells it:
/// `"required"` or `"off"`. Anything else is a `ValueError` naming both.
pub fn hub_name_check_arg(keyword: &str, name: &str) -> PyResult<ScHubNameCheck> {
    name.parse().map_err(|_| {
        pyo3::exceptions::PyValueError::new_err(format!(
            "{keyword} must be 'required' or 'off', got {name:?}"
        ))
    })
}

/// The hub-key-pins keyword (#2855), `keyword` as the class spells it:
/// each `spki-sha256:` and 64 hex digits, up to 8, none twice. A pin that
/// does not parse, a ninth pin or a repeated one is a `ValueError`.
pub fn hub_key_pins_arg(keyword: &str, pins: Vec<String>) -> PyResult<ScHubKeyPins> {
    let parsed = pins
        .iter()
        .enumerate()
        .map(|(index, pin)| {
            pin.parse::<ScKeyPin>().map_err(|error| {
                pyo3::exceptions::PyValueError::new_err(format!(
                    "{keyword}[{index}]: {error}, got {pin:?}"
                ))
            })
        })
        .collect::<PyResult<Vec<_>>>()?;
    ScHubKeyPins::new(parsed)
        .map_err(|error| pyo3::exceptions::PyValueError::new_err(format!("{keyword}: {error}")))
}

fn sc_only(transport: &str, keyword: &str) -> PyResult<()> {
    if transport == "sc" {
        return Ok(());
    }
    Err(pyo3::exceptions::PyValueError::new_err(format!(
        "{keyword} applies only to transport='sc'"
    )))
}

/// The `peer_chain_limit` keyword of `ScHub` and `BACnetNode.sc`, and
/// `sc_peer_chain_limit` of `BACnetClient` and `BACnetServer` (#2891): how many certificates a peer may present, in the
/// transport's own range (1 to 16), whose refusal is the `ValueError`.
pub fn peer_chain_limit_arg(count: usize) -> PyResult<ScPeerChainLimit> {
    ScPeerChainLimit::new(count)
        .map_err(|error| pyo3::exceptions::PyValueError::new_err(error.to_string()))
}

/// The `key_exchange` keyword of `ScHub` and `BACnetNode.sc`, and
/// `sc_key_exchange` of `BACnetClient` and `BACnetServer` (#2871): one of the transport's three policy names. Anything
/// else is a `ValueError` naming them, at construction and before any I/O.
pub fn key_exchange_arg(keyword: &str, name: &str) -> PyResult<ScKeyExchangePolicy> {
    name.parse().map_err(|_| {
        let names: Vec<String> = ScKeyExchangePolicy::ALL
            .iter()
            .map(|policy| format!("'{policy}'"))
            .collect();
        pyo3::exceptions::PyValueError::new_err(format!(
            "{keyword} must be one of {}, got {name:?}",
            names.join(", ")
        ))
    })
}

/// The `sc_authentication` keyword of `BACnetClient` and `BACnetServer`,
/// and `authentication` on `ScHub` and `BACnetNode.sc` (#2872): one of the
/// transport's two policy names, and a policy that may be set beside the
/// key-exchange policy given with it, by the transport's own rule. Anything
/// else is a `ValueError` at construction and before any I/O, naming the
/// two keywords; the TLS configuration refuses the pairing again when it is
/// built.
pub fn authentication_arg(
    (keyword, name): (&str, &str),
    (key_exchange_keyword, key_exchange): (&str, ScKeyExchangePolicy),
) -> PyResult<ScAuthenticationPolicy> {
    let policy: ScAuthenticationPolicy = name.parse().map_err(|_| {
        let names: Vec<String> = ScAuthenticationPolicy::ALL
            .iter()
            .map(|policy| format!("'{policy}'"))
            .collect();
        pyo3::exceptions::PyValueError::new_err(format!(
            "{keyword} must be one of {}, got {name:?}",
            names.join(", ")
        ))
    })?;
    match bacnet_ops::sc_report::authentication_needs(policy, key_exchange) {
        Some(needed) => Err(pyo3::exceptions::PyValueError::new_err(format!(
            "{keyword}='{policy}' needs {key_exchange_keyword}='{needed}', got \
             {key_exchange_keyword}='{key_exchange}'"
        ))),
        None => Ok(policy),
    }
}

/// Require explicit SC credential paths without performing file I/O.
/// `prefix` is what the class puts before each keyword's name: `"sc_"`, or
/// nothing on a constructor of the link's own (`BACnetNode.sc`).
pub fn required_sc_credentials<'a>(
    prefix: &str,
    ca_cert_path: Option<&'a str>,
    client_cert_path: Option<&'a str>,
    client_key_path: Option<&'a str>,
) -> Result<[&'a str; 3], Error> {
    let required = |path: Option<&'a str>, name: &str| {
        path.filter(|path| !path.is_empty()).ok_or_else(|| {
            Error::InvalidConfig(Refusal::text(format!(
                "{prefix}{name} must be a nonempty path for SC mutual TLS"
            )))
        })
    };
    Ok([
        required(ca_cert_path, "ca_cert")?,
        required(client_cert_path, "client_cert")?,
        required(client_key_path, "client_key")?,
    ])
}

/// Build a TLS 1.3 client config using only explicit site trust and
/// credentials: the CA bundle is read and checked before the identity files.
pub fn build_client_tls_config(
    ca_cert_path: Option<&str>,
    client_cert_path: Option<&str>,
    client_key_path: Option<&str>,
    settings: &ScNodeTlsSettings,
) -> Result<ScNodeTlsConfig, Error> {
    let [ca_path, cert_path, key_path] =
        required_sc_credentials("sc_", ca_cert_path, client_cert_path, client_key_path)?;
    Ok(
        ScNodeTlsConfig::from_pem_files(ca_path, cert_path, key_path)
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
                path.0.to_str(),
                Some("missing-identity.pem"),
                Some("missing-key.pem"),
                &ScNodeTlsSettings::default(),
            )
            .err()
            .unwrap()
            .to_string();
            assert!(error.contains(expected), "{error}");
        }
    }
}
