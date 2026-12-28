//! A BACnet/SC port's certificates on another device, from Python (#2852):
//! the `Device` calls over `bacnet_ops::sc_port`'s steps, and what each
//! returns.
//!
//! 1. `sc_port(port)` reads the port: an [`PyScPortFiles`];
//! 2. `stage_sc_certificate(files, slot, pem)` checks the certificate, with
//!    nothing sent when it fails, then empties the slot's File and writes
//!    the certificate whole: an [`PyScStagedCertificate`];
//! 3. `validate_sc_port(port)` has the device judge what waits: an
//!    [`PyScPortValidation`] holding the [`PyScPortVerdict`];
//! 4. `activate_changes(password=...)` puts what waits in force.
//!
//! The steps stay separate calls (Decision (lead, 2026-12-16)): an
//! activation cuts the device's connections and nothing on the client
//! undoes it, so a program sees each step's result before the next. A
//! step's own faults are typed exceptions (`sc_port_errors`). A cancelled
//! call aborts its Future (`py_async`), and what it had sent may still take
//! effect: the stubs tell the program to read the port and stage again.
//!
//! The activation's password is taken per call and stored on no object,
//! and never put in a message or a `repr`. The binding checks it on the
//! caller's str and makes no copy of a refused one; reading the str may
//! make CPython cache a UTF-8 form inside it, but that object is the
//! caller's. The binding keeps its one copy of an accepted password only
//! until the call's Future ends, cleared then. The copies made while the
//! request is encoded and awaits its answer are ordinary memory, not
//! cleared.

use bacnet_ops::label::object_label;
use bacnet_ops::sc_port::{
    CertificateSlot, ScPortFiles, Staged, Validation, Verdict, check_certificate,
};
use bacnet_ops::target::AddressStyle;
use bacnet_types::hex::Hex;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyString, PyTuple};
use zeroize::Zeroizing;

use super::device::PyDevice;
use super::errors::ops_err;
use super::specs::object_arg;
use crate::types::PyObjectIdentifier;

/// The slots by the names `slot=` takes.
const SLOTS: &str = "'operational', 'issuer-1' or 'issuer-2'";

/// A `slot=` argument: `"operational"`, `"issuer-1"` or `"issuer-2"`, the
/// names the `bacnet sc-cert` command takes too.
pub(crate) fn slot_arg(slot: &Bound<'_, PyAny>) -> PyResult<CertificateSlot> {
    let Ok(text) = slot.cast::<PyString>() else {
        return Err(PyTypeError::new_err(format!(
            "slot is {SLOTS}, not {}",
            slot.get_type().name()?
        )));
    };
    let text = text.to_str()?;
    let slot = CertificateSlot::ALL.into_iter().find(|s| s.name() == text);
    slot.ok_or_else(|| PyValueError::new_err(format!("slot is {SLOTS}, not {text:?}")))
}

/// A `pem=` argument's octets: the PEM text as bytes or str.
pub(crate) fn pem_arg(pem: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    if let Ok(bytes) = pem.cast::<PyBytes>() {
        return Ok(bytes.as_bytes().to_vec());
    }
    if let Ok(text) = pem.cast::<PyString>() {
        return Ok(text.to_str()?.as_bytes().to_vec());
    }
    Err(PyTypeError::new_err(format!(
        "pem is a certificate's PEM text, as bytes or str, not {}",
        pem.get_type().name()?
    )))
}

#[pymethods]
impl PyDevice {
    /// Read `port`, a Network Port on the device, for its certificates, as
    /// an `ScPortFiles`: that it is a BACnet/SC port of protocol revision
    /// 24 or later, and the File each certificate is in. One
    /// ReadPropertyMultiple, or ReadProperty each once the device has
    /// refused that. `port` is an `ObjectIdentifier` or text
    /// (`"network-port:1"`).
    ///
    /// On await: BacnetNotScPortError for another object type (nothing
    /// sent) or network type, BacnetNoCertificateFilesError when the port
    /// names no File for a certificate, and the device's refusal or
    /// silence as for a read. An Abort that ended the read of a certificate
    /// File's reference raises BacnetAbortError, not
    /// BacnetNoCertificateFilesError: it isn't the port's answer.
    fn sc_port<'py>(
        &self,
        py: Python<'py>,
        port: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let port = object_arg(port)?;
        self.call(py, move |device, style| async move {
            let files = device.sc_port(port).await;
            let files = files.map_err(|error| ops_err(error, style))?;
            Ok(PyScPortFiles::new(files, style))
        })
    }

    /// Put `pem`, one PEM certificate as bytes or str, in `slot`
    /// (`"operational"`, `"issuer-1"` or `"issuer-2"`) of the port `files`
    /// names, as an `ScStagedCertificate`. It waits until an activation.
    ///
    /// Checked first, with nothing sent: a wrong type raises TypeError, and
    /// a slot name, or a certificate the slot doesn't take (not one PEM
    /// CERTIFICATE block of at most 64 KiB the TLS library reads, or a CA's
    /// certificate for the operational slot, or not a CA's for an issuer
    /// slot), ValueError, before the Future is made. Then two requests to
    /// the slot's File: File_Size 0 and the certificate from its start.
    ///
    /// On await, with nothing sent: BacnetOtherDeviceError when `files`
    /// was read at another address than the handle sends to now, and
    /// BacnetCertificateUnsendableError when the certificate's write could
    /// not go. The device's Error or Reject to File_Size 0 raises as a
    /// write's, the File as it was; to the certificate's write, or when
    /// that never went, as another device claimed the instance in between,
    /// BacnetFileEmptiedError, the File empty. Any other end of either
    /// write (no answer, an Abort, a failure as it was sent) raises
    /// BacnetFileMayBeEmptyError, whose `emptied` says whether File_Size 0
    /// was confirmed: stage the certificate again. A cancelled call raises
    /// CancelledError or TimeoutError in place of these, with what the File
    /// holds not known: read the port and stage again.
    #[pyo3(signature = (files, slot, pem))]
    fn stage_sc_certificate<'py>(
        &self,
        py: Python<'py>,
        files: &Bound<'py, PyAny>,
        slot: &Bound<'py, PyAny>,
        pem: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let files = files.cast::<PyScPortFiles>().map_err(|_| {
            PyTypeError::new_err(format!(
                "files is the ScPortFiles sc_port() returned, not {}",
                files
                    .get_type()
                    .name()
                    .map_or_else(|_| "?".into(), |n| n.to_string())
            ))
        })?;
        let files = files.get().files.clone();
        let slot = slot_arg(slot)?;
        let pem = pem_arg(pem)?;
        check_certificate(slot, &pem).map_err(|fault| PyValueError::new_err(fault.to_string()))?;
        self.call(py, move |device, style| async move {
            let staged = device.stage_sc_certificate(&files, slot, &pem).await;
            let staged = staged.map_err(|error| ops_err(error, style))?;
            Ok(PyScStagedCertificate::new(&staged, style))
        })
    }

    /// Have the device judge the changes waiting on `port`, a BACnet/SC
    /// Network Port, as an `ScPortValidation`: VALIDATE_CHANGES written to
    /// its Command, which changes nothing, then its
    /// Command_Validation_Result read, the verdict.
    ///
    /// On await: BacnetNotScPortError for another object type, nothing
    /// sent; the device's refusal of the write, or no answer to it, as a
    /// write's; then BacnetVerdictUnreadError when the device took the
    /// Command and the verdict's read failed (its `__cause__`). A
    /// cancelled call may have had its Command taken: validate again.
    fn validate_sc_port<'py>(
        &self,
        py: Python<'py>,
        port: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let port = object_arg(port)?;
        self.call(py, move |device, style| async move {
            let validation = device.validate_sc_port(port).await;
            let validation = validation.map_err(|error| ops_err(error, style))?;
            Ok(ReadValidation(validation, style))
        })
    }

    /// Have the device put the changes waiting on its ports in force: one
    /// ReinitializeDevice ACTIVATE_CHANGES, with `password` when the device
    /// asks for one. Returns the address it went to. A BACnet/SC port then
    /// drops its connections and connects again under what it runs now, so
    /// a client that reaches the device through it loses the device until
    /// then, or for good when the new set doesn't fit its hub. Nothing
    /// here undoes it.
    ///
    /// An empty `password`, or one longer than 20 characters, raises
    /// ValueError before the Future is made, and one that is not a str
    /// TypeError. On await, the device's refusal or no answer raises as a
    /// write's: with no answer the activation may or may not have run, and
    /// a cancelled call may have started it. The password is in no message
    /// and no `repr`.
    ///
    /// The password is checked on the caller's str, so the binding makes
    /// no copy of a refused one (a UTF-8 form CPython may cache inside the
    /// str is the caller's object); the one copy made here is cleared when
    /// the Future ends, however it ends. The copies the request makes while
    /// it is encoded and awaits its answer are not cleared.
    #[pyo3(signature = (*, password=None))]
    fn activate_changes<'py>(
        &self,
        py: Python<'py>,
        password: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let password = match password.filter(|p| !p.is_none()) {
            None => None,
            Some(password) => {
                let Ok(text) = password.cast::<PyString>() else {
                    return Err(PyTypeError::new_err(format!(
                        "password is a str or None, not {}",
                        password.get_type().name()?
                    )));
                };
                let text = text.to_str()?;
                crate::reinitialize::password_limit("password", Some(text))?;
                Some(Zeroizing::new(text.to_owned()))
            }
        };
        self.call(py, move |device, style| async move {
            let at = device.activate_changes(password.as_deref().map(String::as_str));
            let at = at.await.map_err(|error| ops_err(error, style))?;
            Ok(at.styled(style))
        })
    }
}

/// A BACnet/SC port on another device, as `Device.sc_port` read it: the
/// File each of its certificates is in, as the device names them. What
/// `Device.stage_sc_certificate` takes.
#[pyclass(name = "ScPortFiles", module = "rusty_bacnet", frozen)]
pub(crate) struct PyScPortFiles {
    files: ScPortFiles,
    address: String,
}

impl PyScPortFiles {
    fn new(files: ScPortFiles, style: AddressStyle) -> Self {
        let address = files.device.styled(style);
        Self { files, address }
    }
}

#[pymethods]
impl PyScPortFiles {
    /// Where the device answered the read, as text `BACnetClient.device`
    /// reads back.
    #[getter]
    fn address(&self) -> &str {
        &self.address
    }

    /// The Network Port.
    #[getter]
    fn port(&self) -> PyObjectIdentifier {
        PyObjectIdentifier::from_rust(self.files.port)
    }

    /// The File of each slot: operational, issuer-1, issuer-2.
    #[getter]
    fn certificates<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(
            py,
            self.files.certificates.map(PyObjectIdentifier::from_rust),
        )
    }

    /// The File of `slot`: `"operational"`, `"issuer-1"` or `"issuer-2"`.
    fn file(&self, slot: &Bound<'_, PyAny>) -> PyResult<PyObjectIdentifier> {
        Ok(PyObjectIdentifier::from_rust(
            self.files.file(slot_arg(slot)?),
        ))
    }

    /// The File the port's certificate signing request is in, when it
    /// names one.
    #[getter]
    fn signing_request(&self) -> Option<PyObjectIdentifier> {
        self.files
            .signing_request
            .map(PyObjectIdentifier::from_rust)
    }

    /// Whether changes wait on the port, when it said; else None.
    #[getter]
    fn changes_pending(&self) -> Option<bool> {
        self.files.changes_pending
    }

    fn __repr__(&self) -> String {
        let pending = match self.files.changes_pending {
            Some(true) => "True",
            Some(false) => "False",
            None => "None",
        };
        format!(
            "ScPortFiles(address='{}', port='{}', changes_pending={pending})",
            self.address,
            object_label(self.files.port)
        )
    }

    /// Refuses `copy` and `pickle`. See [`crate::types::not_picklable`].
    fn __reduce__(slf: &Bound<'_, Self>) -> PyResult<()> {
        Err(crate::types::not_picklable(slf.as_any()))
    }
}

/// A certificate the device took into one of its port's Files, as
/// `Device.stage_sc_certificate` returns it. It waits on the port until an
/// activation.
#[pyclass(name = "ScStagedCertificate", module = "rusty_bacnet", frozen)]
pub(crate) struct PyScStagedCertificate {
    address: String,
    port: bacnet_types::primitives::ObjectIdentifier,
    slot: CertificateSlot,
    file: bacnet_types::primitives::ObjectIdentifier,
    sha256: [u8; 32],
    octets: usize,
}

impl PyScStagedCertificate {
    fn new(staged: &Staged, style: AddressStyle) -> Self {
        Self {
            address: staged.device.styled(style),
            port: staged.port,
            slot: staged.slot,
            file: staged.file,
            sha256: staged.sha256,
            octets: staged.octets,
        }
    }
}

#[pymethods]
impl PyScStagedCertificate {
    /// Where it went, as text `BACnetClient.device` reads back.
    #[getter]
    fn address(&self) -> &str {
        &self.address
    }

    /// The Network Port.
    #[getter]
    fn port(&self) -> PyObjectIdentifier {
        PyObjectIdentifier::from_rust(self.port)
    }

    /// The slot: `"operational"`, `"issuer-1"` or `"issuer-2"`.
    #[getter]
    fn slot(&self) -> &'static str {
        self.slot.name()
    }

    /// The File it went into.
    #[getter]
    fn file(&self) -> PyObjectIdentifier {
        PyObjectIdentifier::from_rust(self.file)
    }

    /// The certificate's SHA-256 fingerprint: the digest of its DER, as
    /// `ScInspectedCertificate.sha256` gives it.
    #[getter]
    fn sha256<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.sha256)
    }

    /// How many octets of PEM text went.
    #[getter]
    fn octets(&self) -> usize {
        self.octets
    }

    fn __repr__(&self) -> String {
        format!(
            "ScStagedCertificate(address='{}', slot='{}', file='{}', sha256='{}')",
            self.address,
            self.slot.name(),
            object_label(self.file),
            Hex::lower(&self.sha256)
        )
    }

    /// Refuses `copy` and `pickle`. See [`crate::types::not_picklable`].
    fn __reduce__(slf: &Bound<'_, Self>) -> PyResult<()> {
        Err(crate::types::not_picklable(slf.as_any()))
    }
}

/// What a device said of the changes waiting on a BACnet/SC port, as
/// `Device.validate_sc_port` returns it.
#[pyclass(name = "ScPortValidation", module = "rusty_bacnet", frozen)]
pub(crate) struct PyScPortValidation {
    address: String,
    port: bacnet_types::primitives::ObjectIdentifier,
    verdict: Py<PyScPortVerdict>,
}

/// A validation on its way to Python: made an `ScPortValidation` where the
/// bridge attaches, as the verdict it holds is a Python object.
pub(crate) struct ReadValidation(Validation, AddressStyle);

impl<'py> IntoPyObject<'py> for ReadValidation {
    type Target = PyScPortValidation;
    type Output = Bound<'py, PyScPortValidation>;
    type Error = PyErr;

    fn into_pyobject(self, py: Python<'py>) -> PyResult<Self::Output> {
        let ReadValidation(validation, style) = self;
        let verdict = Py::new(py, PyScPortVerdict(validation.verdict))?;
        Bound::new(
            py,
            PyScPortValidation {
                address: validation.device.styled(style),
                port: validation.port,
                verdict,
            },
        )
    }
}

#[pymethods]
impl PyScPortValidation {
    /// Where the device answered, as text `BACnetClient.device` reads back.
    #[getter]
    fn address(&self) -> &str {
        &self.address
    }

    /// The Network Port.
    #[getter]
    fn port(&self) -> PyObjectIdentifier {
        PyObjectIdentifier::from_rust(self.port)
    }

    /// The port's Command_Validation_Result after the VALIDATE_CHANGES.
    #[getter]
    fn verdict(&self, py: Python<'_>) -> Py<PyScPortVerdict> {
        self.verdict.clone_ref(py)
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        Ok(format!(
            "ScPortValidation(address='{}', port='{}', verdict={})",
            self.address,
            object_label(self.port),
            self.verdict.get().repr_text(py)?
        ))
    }

    /// Refuses `copy` and `pickle`. See [`crate::types::not_picklable`].
    fn __reduce__(slf: &Bound<'_, Self>) -> PyResult<()> {
        Err(crate::types::not_picklable(slf.as_any()))
    }
}

/// A BACnet/SC port's Command_Validation_Result: whether the changes
/// waiting on the port passed the device's checks, and why not. Read as
/// words with `str()`: `passed`, or `failed`, then the value as a read
/// shows it, or `undecoded` and the octets in hex.
#[pyclass(name = "ScPortVerdict", module = "rusty_bacnet", frozen)]
pub(crate) struct PyScPortVerdict(Verdict);

impl PyScPortVerdict {
    /// The verdict a value `health` gives, read as `Verdict::of` reads the
    /// property's octets: one rule for what passes.
    pub(crate) fn of_health(
        health: &bacnet_types::constructed::BACnetHealth,
    ) -> Result<Self, bacnet_types::error::Error> {
        let mut octets = bytes::BytesMut::new();
        bacnet_encoding::constructed::sc_port::encode_health(&mut octets, health)?;
        Ok(Self(Verdict::of(&octets)))
    }

    /// `ScPortVerdict('...')`, the text quoted as Python's `repr` quotes
    /// a str: its details are the device's, so whatever they hold is
    /// escaped.
    fn repr_text(&self, py: Python<'_>) -> PyResult<String> {
        let text = PyString::new(py, &self.0.to_string()).repr()?;
        Ok(format!("ScPortVerdict({text})"))
    }
}

#[pymethods]
impl PyScPortVerdict {
    /// Whether the changes passed: the result is OBJECT / SUCCESS.
    #[getter]
    fn passed(&self) -> bool {
        self.0.passed()
    }

    /// The value, as a `Health` mapping (`timestamp`, `result` as
    /// `(ErrorClass, ErrorCode)`, `property`, `details`); None when it
    /// isn't one BACnetHealth.
    #[getter]
    fn health<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
        self.0
            .health()
            .map(|health| crate::types::health_to_py(py, health).map(Bound::into_any))
            .transpose()
    }

    /// The octets as read, only when they don't hold one BACnetHealth;
    /// else None.
    #[getter]
    fn octets<'py>(&self, py: Python<'py>) -> Option<Bound<'py, PyBytes>> {
        match &self.0 {
            Verdict::Undecoded(octets) => Some(PyBytes::new(py, octets)),
            _ => None,
        }
    }

    fn __str__(&self) -> String {
        self.0.to_string()
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        self.repr_text(py)
    }

    /// Refuses `copy` and `pickle`. See [`crate::types::not_picklable`].
    fn __reduce__(slf: &Bound<'_, Self>) -> PyResult<()> {
        Err(crate::types::not_picklable(slf.as_any()))
    }
}

/// Register the classes.
pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyScPortFiles>()?;
    m.add_class::<PyScStagedCertificate>()?;
    m.add_class::<PyScPortValidation>()?;
    m.add_class::<PyScPortVerdict>()
}
