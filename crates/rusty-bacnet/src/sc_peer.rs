//! Frozen Python copies of the shared Rust certificate interpretation.

use bacnet_transport::sc::{ScCertificateRejection, ScConnectError, ScHubPeerInfo, ScTlsFailure};
use bacnet_transport::sc_tls::{
    ScCertificateMetadata, ScHandshakeKind, ScPeerCertificate, ScSubjectAltName,
    ScUntrustedPeerInfo,
};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyTuple};

/// Untrusted historical evidence from one rejected outbound TLS attempt.
#[pyclass(name = "ScUntrustedPeerInfo", module = "rusty_bacnet", frozen)]
pub(crate) struct PyScUntrustedPeerInfo(pub(crate) ScUntrustedPeerInfo);

#[pymethods]
impl PyScUntrustedPeerInfo {
    #[getter]
    fn peer_address(&self) -> String {
        self.0.peer_address().to_string()
    }
    #[getter]
    fn server_name(&self) -> &str {
        self.0.server_name()
    }
    #[getter]
    fn certificates<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        certificate_tuple(py, self.0.certificates())
    }
    fn __repr__(&self) -> String {
        format!(
            "ScUntrustedPeerInfo(kept_certificates={})",
            self.0.certificates().len()
        )
    }
}

/// A session report as the plain dict every surface serializes.
pub(crate) fn tls_dict(
    py: Python<'_>,
    session: &bacnet_transport::sc::ScTlsSession,
) -> PyResult<Py<PyAny>> {
    let report = bacnet_ops::sc_report::ScTlsReport::of(session);
    let json = serde_json::to_value(report).unwrap_or_default();
    crate::high_level::json_to_py(py, &json)
}

/// A key-exchange refusal as a plain dict: `kind`, `policy`, `negotiated`,
/// `detail` and `hint`.
pub(crate) fn key_exchange_failure_dict(
    py: Python<'_>,
    failure: bacnet_transport::sc::ScKeyExchangeFailure,
) -> PyResult<Py<PyAny>> {
    let report = bacnet_ops::sc_report::ScKeyExchangeFailureReport::of(failure);
    let json = serde_json::to_value(report).unwrap_or_default();
    crate::high_level::json_to_py(py, &json)
}

/// The key-exchange refusal behind a failed BACnet/SC dial, if that is
/// what `io` carries. `message` then ends with the hint: what to check,
/// and never a lower policy. A dial this end's authentication policy
/// refused (#2872) gets its own hint the same way, and returns `None`: the
/// typed cause it carries is the key exchange's alone.
pub(crate) fn key_exchange_refusal(
    io: &std::io::Error,
    message: &mut String,
) -> Option<bacnet_transport::sc::ScKeyExchangeFailure> {
    let ScConnectError::WebSocket { tls: Some(tls), .. } = ScConnectError::from_io_error(io)?
    else {
        return None;
    };
    match tls {
        ScTlsFailure::KeyExchange(failure) => {
            message.push_str(". ");
            message.push_str(&bacnet_ops::sc_report::key_exchange_hint(*failure));
            Some(*failure)
        }
        ScTlsFailure::Authentication(failure) => {
            message.push_str(". ");
            message.push_str(&bacnet_ops::sc_report::authentication_hint(*failure));
            None
        }
        _ => None,
    }
}

/// A certificate chain this end refused for its length (#2891), as a plain
/// dict (#2889): `presented`, how many certificates the peer presented,
/// its leaf included, and `limit`, this end's peer chain limit. None for
/// any other TLS failure.
pub(crate) fn peer_chain_refusal_dict(
    py: Python<'_>,
    failure: ScTlsFailure,
) -> PyResult<Option<Py<PyAny>>> {
    let ScTlsFailure::PeerCertificate(ScCertificateRejection::TooManyCertificates {
        presented,
        limit,
    }) = failure
    else {
        return Ok(None);
    };
    let dict = PyDict::new(py);
    dict.set_item("presented", presented)?;
    dict.set_item("limit", limit.get())?;
    Ok(Some(dict.into_any().unbind()))
}

/// The BACnet/SC causes `BacnetTransportError` carries, each None on the
/// class: `sc_untrusted_peer`, `sc_key_exchange_failure` and
/// `sc_peer_chain_refusal`.
pub(crate) fn declare_causes(namespace: &Bound<'_, PyDict>) -> PyResult<()> {
    let py = namespace.py();
    for name in [
        "sc_untrusted_peer",
        "sc_key_exchange_failure",
        "sc_peer_chain_refusal",
    ] {
        namespace.set_item(name, py.None())?;
    }
    Ok(())
}

/// Set the typed causes of a failed BACnet/SC dial on its transport error:
/// `sc_untrusted_peer` when `io` kept the peer's certificates,
/// `sc_key_exchange_failure` for `refusal`, and `sc_peer_chain_refusal`
/// when `io` is this end refusing the peer's chain for its length.
pub(crate) fn set_causes(
    error: &Bound<'_, PyAny>,
    io: &std::io::Error,
    refusal: Option<bacnet_transport::sc::ScKeyExchangeFailure>,
) -> PyResult<()> {
    let py = error.py();
    let connect = ScConnectError::from_io_error(io);
    if let Some(info) = connect.and_then(ScConnectError::untrusted_peer_info) {
        let info = Py::new(py, PyScUntrustedPeerInfo(info.clone()))?;
        error.setattr("sc_untrusted_peer", info)?;
    }
    if let Some(failure) = refusal {
        error.setattr(
            "sc_key_exchange_failure",
            key_exchange_failure_dict(py, failure)?,
        )?;
    }
    let chain = match connect.and_then(ScConnectError::tls_failure) {
        Some(failure) => peer_chain_refusal_dict(py, failure)?,
        None => None,
    };
    if let Some(chain) = chain {
        error.setattr("sc_peer_chain_refusal", chain)?;
    }
    Ok(())
}

fn certificate_tuple<'py>(
    py: Python<'py>,
    certificates: &[ScPeerCertificate],
) -> PyResult<Bound<'py, PyTuple>> {
    PyTuple::new(
        py,
        certificates
            .iter()
            .map(|cert| Py::new(py, PyScPeerCertificate(cert.clone())))
            .collect::<PyResult<Vec<_>>>()?,
    )
}

/// Historical observation of an accepted active Hub. Owns data only.
#[pyclass(name = "ScPeerInfo", module = "rusty_bacnet", frozen)]
pub(crate) struct PyScPeerInfo(pub(crate) ScHubPeerInfo);

#[pymethods]
impl PyScPeerInfo {
    #[getter]
    fn connection_id(&self) -> u64 {
        self.0.tls().connection_id()
    }
    #[getter]
    fn observed_at_unix(&self) -> f64 {
        match self.0.observed_at().duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_secs_f64(),
            Err(e) => -e.duration().as_secs_f64(),
        }
    }
    #[getter]
    fn peer_address(&self) -> String {
        self.0.tls().peer_address().to_string()
    }
    #[getter]
    fn server_name(&self) -> &str {
        self.0.tls().server_name()
    }
    #[getter]
    fn handshake_kind(&self) -> &'static str {
        match self.0.tls().handshake_kind() {
            ScHandshakeKind::Full => "full",
            ScHandshakeKind::Resumed => "resumed",
            // `Unknown`, and any kind a later transport adds.
            _ => "unknown",
        }
    }
    #[getter]
    fn protocol_version(&self) -> Option<&'static str> {
        // The spelling these two getters have always had (the TLS library's
        // debug names), kept until the Python surface takes the typed
        // session report (#2871).
        match self.0.tls().session().version()? {
            bacnet_transport::sc_tls::ScTlsVersion::Tls13 => Some("TLSv1_3"),
            _ => None,
        }
    }
    #[getter]
    fn cipher_suite(&self) -> Option<String> {
        let name = self.0.tls().session().cipher_suite()?.name()?;
        Some(name.replacen("TLS_", "TLS13_", 1))
    }
    /// What the TLS handshake negotiated, as a dict with the names every
    /// surface uses (#2871): `side`, `key_exchange_policy`,
    /// `key_exchange_policy_note`, `key_exchange_fips_fallback`,
    /// `key_exchange_group`, `key_exchange_kind`, `tls_version`,
    /// `cipher_suite`, `handshake`,
    /// `hello_retry`, `leaf`, `leaf_authentication`, `presented` and
    /// `presented_omitted`.
    #[getter]
    fn tls(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        tls_dict(py, self.0.tls().session())
    }
    /// The key-exchange group's IANA name, such as `"X25519MLKEM768"`.
    #[getter]
    fn key_exchange_group(&self) -> Option<String> {
        let group = self.0.tls().session().key_exchange()?;
        Some(group.to_string())
    }
    /// `"hybrid"`, `"classical"` or `"unknown"`.
    #[getter]
    fn key_exchange_kind(&self) -> &'static str {
        self.0.tls().session().key_exchange_kind().as_str()
    }
    /// This end's policy at the handshake, such as `"prefer-hybrid"`.
    #[getter]
    fn key_exchange_policy(&self) -> &'static str {
        self.0.tls().session().key_exchange_policy().as_str()
    }
    /// This end's authentication policy at the handshake (#2872), such as
    /// `"any-supported"`.
    #[getter]
    fn authentication_policy(&self) -> &'static str {
        self.0.tls().session().authentication_policy().as_str()
    }
    /// Whether a full handshake took a HelloRetryRequest; None when the
    /// TLS library does not say (a resumed handshake).
    #[getter]
    fn hello_retry(&self) -> Option<bool> {
        self.0.tls().session().hello_retry()
    }
    #[getter]
    fn leaf_sha256<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, self.0.tls().leaf_sha256())
    }
    #[getter]
    fn certificates<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        certificate_tuple(py, self.0.tls().certificates())
    }
    fn __repr__(&self) -> String {
        format!(
            "ScPeerInfo(connection_id={}, handshake_kind='{}', certificate_count={})",
            self.connection_id(),
            self.handshake_kind(),
            self.0.tls().certificates().len()
        )
    }
}

/// Original DER with optional display metadata; not a validation verdict.
#[pyclass(name = "ScPeerCertificate", module = "rusty_bacnet", frozen)]
pub(crate) struct PyScPeerCertificate(ScPeerCertificate);

#[pymethods]
impl PyScPeerCertificate {
    #[getter]
    fn der<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, self.0.der())
    }
    #[getter]
    fn metadata(&self) -> Option<PyScCertificateMetadata> {
        self.0.metadata().cloned().map(PyScCertificateMetadata)
    }
    #[getter]
    fn inspection_error(&self) -> Option<&'static str> {
        self.0
            .metadata()
            .is_none()
            .then_some("certificate_parse_failed")
    }
    fn __repr__(&self) -> String {
        format!(
            "ScPeerCertificate(der_len={}, metadata_available={})",
            self.0.der().len(),
            self.0.metadata().is_some()
        )
    }
}

/// Bounded ASCII-escaped names/OIDs and signed Unix validity dates.
#[pyclass(name = "ScCertificateMetadata", module = "rusty_bacnet", frozen)]
pub(crate) struct PyScCertificateMetadata(pub(crate) ScCertificateMetadata);

#[pymethods]
impl PyScCertificateMetadata {
    #[getter]
    fn subject(&self) -> &str {
        self.0.subject()
    }
    #[getter]
    fn issuer(&self) -> &str {
        self.0.issuer()
    }
    #[getter]
    fn not_before_unix(&self) -> i64 {
        self.0.not_before_unix()
    }
    #[getter]
    fn not_after_unix(&self) -> i64 {
        self.0.not_after_unix()
    }
    #[getter]
    fn public_key_algorithm_oid(&self) -> &str {
        self.0.public_key_algorithm_oid()
    }
    #[getter]
    fn signature_algorithm_oid(&self) -> &str {
        self.0.signature_algorithm_oid()
    }
    #[getter]
    fn text_truncated(&self) -> bool {
        self.0.text_truncated()
    }
    /// The DNS, URI, email and IP Subject Alternative Names, in certificate
    /// order (#2022). Other name forms are left out.
    #[getter]
    fn subject_alt_names<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(
            py,
            self.0
                .subject_alt_names()
                .iter()
                .filter(|name| PyScSubjectAltName::kind_of(name).is_some())
                .map(|name| Py::new(py, PyScSubjectAltName(name.clone())))
                .collect::<PyResult<Vec<_>>>()?,
        )
    }
    fn __repr__(&self) -> &'static str {
        "ScCertificateMetadata(...)"
    }
}

/// One Subject Alternative Name exactly as the certificate wrote it: no case
/// folding, wildcards as written. Compare for equality, never by suffix. Its
/// repr shows the kind only.
#[pyclass(name = "ScSubjectAltName", module = "rusty_bacnet", frozen)]
pub(crate) struct PyScSubjectAltName(ScSubjectAltName);

impl PyScSubjectAltName {
    fn kind_of(name: &ScSubjectAltName) -> Option<&'static str> {
        match name {
            ScSubjectAltName::Dns(_) => Some("dns"),
            ScSubjectAltName::Uri(_) => Some("uri"),
            ScSubjectAltName::Email(_) => Some("email"),
            ScSubjectAltName::Ip(_) => Some("ip"),
            _ => None,
        }
    }
}

#[pymethods]
impl PyScSubjectAltName {
    /// `"dns"`, `"uri"`, `"email"` or `"ip"`.
    #[getter]
    fn kind(&self) -> &'static str {
        Self::kind_of(&self.0).unwrap_or("other")
    }
    /// The name: a `str`, or an `ipaddress.IPv4Address` or `IPv6Address`
    /// for an IP name.
    #[getter]
    fn value<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match &self.0 {
            ScSubjectAltName::Dns(name)
            | ScSubjectAltName::Uri(name)
            | ScSubjectAltName::Email(name) => Ok(name.into_pyobject(py)?.into_any()),
            ScSubjectAltName::Ip(address) => address.into_pyobject(py),
            _ => Ok(py.None().into_bound(py)),
        }
    }
    fn __repr__(&self) -> String {
        format!("ScSubjectAltName(kind='{}')", self.kind())
    }
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyScUntrustedPeerInfo>()?;
    m.add_class::<PyScPeerInfo>()?;
    m.add_class::<PyScPeerCertificate>()?;
    m.add_class::<PyScCertificateMetadata>()?;
    m.add_class::<PyScSubjectAltName>()?;
    Ok(())
}
