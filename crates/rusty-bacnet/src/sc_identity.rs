//! Owned node identity at the Python configuration boundary; no I/O or generation.

use pyo3::{PyResult, exceptions::PyValueError};

/// The BACnet/SC port profile of the three certificate File keywords
/// (#2852): each instance left out keeps the one
/// `ScCertificateFiles::DEFAULT` gives. Four instances that are not
/// distinct, or one that can't be addressed, raise ValueError.
pub(crate) fn port_profile(
    operational_certificate_file: Option<u32>,
    issuer_certificate_files: Option<(u32, u32)>,
    certificate_signing_request_file: Option<u32>,
) -> PyResult<bacnet_objects::network_port::ScPortProfile> {
    use bacnet_objects::network_port::{ScCertificateFiles, ScPortProfile};
    let default = ScCertificateFiles::DEFAULT;
    let files = ScCertificateFiles {
        operational: operational_certificate_file.unwrap_or(default.operational),
        issuers: issuer_certificate_files
            .map_or(default.issuers, |(first, second)| [first, second]),
        signing_request: certificate_signing_request_file.unwrap_or(default.signing_request),
    };
    files
        .check()
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(ScPortProfile::default().with_certificate_files(files))
}
