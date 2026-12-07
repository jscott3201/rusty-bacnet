//! Owned node identity at the Python configuration boundary; no I/O or generation.

use pyo3::{PyResult, exceptions::PyValueError};

pub(crate) fn device_uuid(transport: &str, value: Option<Vec<u8>>) -> PyResult<[u8; 16]> {
    // Like the other SC options, this option is unused for non-SC transports.
    if transport != "sc" {
        return Ok([0; 16]);
    }
    let value = value
        .ok_or_else(|| PyValueError::new_err("sc_device_uuid is required for SC transport"))?;
    let uuid: [u8; 16] = value
        .try_into()
        .map_err(|_| PyValueError::new_err("sc_device_uuid must be exactly 16 bytes"))?;
    if uuid == [0; 16] {
        return Err(PyValueError::new_err("sc_device_uuid must not be all zero"));
    }
    Ok(uuid)
}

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
