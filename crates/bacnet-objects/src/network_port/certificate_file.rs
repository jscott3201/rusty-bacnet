//! The File objects a BACnet/SC port names for its certificates (#2852).
//!
//! Addendum 135-2020cc has an SC port name a File for its operational
//! certificate, two for its issuers and one for its certificate signing
//! request (Clauses 12.56.Y24 to Y26). The server creates them when it
//! publishes the port at claim 24 and later. The database won't remove or
//! replace one while it is served.
//!
//! A File holds one PEM block labelled as a certificate or a signing
//! request, of no more than 64 KiB, and any peer may read it back. This
//! crate checks the label and the framing only, not what the block's
//! base64 decodes to: it has no TLS library. The server that takes a
//! write has its TLS library parse the block as a certificate before the
//! write is decided (`bacnet-server`, built with `sc-tls`), and refuses
//! every such write when it is built without one; so a key put under a
//! certificate label is refused there, not here. A block of the label
//! `PRIVATE KEY`, or any other, is refused here.
//!
//! **Writes.** What a certificate File holds becomes the device's identity
//! or its trust at the next activation, so nothing that holds the object
//! can change it: its `write_property` refuses every property, and it
//! lends no File storage to write and no File configuration, to a
//! handler, an object writing for a peer or the application alike. The
//! one way in is `CertificateFile::write`, which only the database's
//! [`apply_sc_certificate_write_internal`](crate::database::ObjectDatabase::apply_sc_certificate_write_internal)
//! reaches, with a change token (`sc_change`). The signing request's File
//! takes no write at all: the server puts the request in it, at its start
//! and after an activation that changes the operational certificate.
//!
//! **A write carries a whole certificate.** A stream write must start at
//! the File's first octet, be one PEM `CERTIFICATE` block and nothing
//! else within 64 KiB, and be no shorter than what the File holds: a
//! stream write shortens no File, and the tail of an earlier certificate
//! behind a new one is not one block. A writer with a shorter certificate
//! writes File_Size 0 first, the only size a write of File_Size takes. So
//! a File holds nothing, or exactly the octets of one such write; a part
//! of a certificate, a second block and a block of another label never
//! reach it.
//!
//! **Read_Only** reads FALSE on the operational and issuer Files of a port
//! that takes changes (`ScPort::takes_changes`), and TRUE on any other:
//! where no write can take effect. On a port that lends a hub it reads
//! FALSE too, as Clauses 12.56.Y24 and Y25 have these Files take writes,
//! and every write is refused by a local rule the PICS names (Decision
//! (maintainer, 2026-12-07)). The database sets
//! it at a publication and when a server takes the ports; a write is
//! judged against the port as it stands then, whatever Read_Only read.
//! A File reads what was last written to it; whether that is in effect is
//! the port's to say (Changes_Pending), which keeps the activated copy.

use crate::prelude::*;
use alloc::borrow::Cow;
use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::error::{Error, Refusal};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::sc_port::is_one_pem_block;

use crate::common;
use crate::file::{FileObject, FileRecordRead, FileStorage, FileStreamRead, FileWriteStart};
use crate::property_metadata::{PropertyMetadata, PropertyWriteCapability};
use crate::traits::BACnetObject;

/// The most a certificate File holds, in octets (design note §7.4).
pub const MAX_CERTIFICATE_FILE_OCTETS: usize = bacnet_types::sc_port::MAX_CERTIFICATE_PEM_OCTETS;

/// Which certificate a File holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CertificateKind {
    /// The port's operational certificate (Y24).
    Operational,
    /// The first or second issuer certificate (Y25).
    Issuer(u8),
    /// The certificate signing request (Y26).
    SigningRequest,
}

impl CertificateKind {
    /// The PEM label the File's one block carries.
    fn label(self) -> &'static str {
        match self {
            Self::SigningRequest => "CERTIFICATE REQUEST",
            _ => "CERTIFICATE",
        }
    }

    /// The File's Object_Name, after its port's.
    fn name(self, port: &str) -> String {
        match self {
            Self::Operational => format!("{port}-operational-certificate"),
            Self::Issuer(slot) => format!("{port}-issuer-certificate-{slot}"),
            Self::SigningRequest => format!("{port}-certificate-signing-request"),
        }
    }

    /// The four kinds, in the order of
    /// [`ScCertificateFiles::instances`](super::ScCertificateFiles::instances).
    pub(crate) const ALL: [Self; 4] = [
        Self::Operational,
        Self::Issuer(1),
        Self::Issuer(2),
        Self::SigningRequest,
    ];
}

/// A write to a certificate File, as a change token allows it.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub enum ScCertificateWrite<'a> {
    /// An AtomicWriteFile stream write of `data` at `start`.
    Stream {
        /// Where the request starts the write.
        start: FileWriteStart,
        /// The octets written.
        data: &'a [u8],
    },
    /// A write of File_Size.
    Size(u64),
}

/// One certificate File of a BACnet/SC port: a stream-access File that
/// refuses every change but a write through its port's token. See the
/// module docs.
pub(crate) struct CertificateFile {
    file: FileObject,
    /// The port that names this File.
    port: ObjectIdentifier,
    kind: CertificateKind,
}

impl CertificateFile {
    /// The File `instance` of the port `port`, named `port_name`, holding
    /// `pem` (empty when `None`).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] for PEM text that is not exactly one block
    /// of the kind's label within [`MAX_CERTIFICATE_FILE_OCTETS`].
    pub(crate) fn new(
        instance: u32,
        port: ObjectIdentifier,
        port_name: &str,
        kind: CertificateKind,
        pem: Option<&[u8]>,
    ) -> Result<Self, Error> {
        let mut file = FileObject::new(instance, kind.name(port_name), "application/x-pem-file")?;
        file.set_max_file_size(MAX_CERTIFICATE_FILE_OCTETS as u64);
        if let Some(pem) = pem {
            check_pem(pem, kind.label())?;
            file.set_data(pem.to_vec());
        }
        file.set_read_only(true);
        Ok(Self { file, port, kind })
    }

    /// The port that names this File, and which of its certificates the
    /// File holds.
    pub(crate) fn named_by(&self) -> (ObjectIdentifier, CertificateKind) {
        (self.port, self.kind)
    }

    /// What the File holds.
    pub(crate) fn pem(&self) -> &[u8] {
        self.file.data()
    }

    /// Whether this File can hold `pem`, what a server's start puts in
    /// force for its port (`sc_start`): nothing, or one PEM block of the
    /// File's kind, as a publication checks it.
    pub(crate) fn check_in_force(&self, pem: &[u8]) -> Result<(), Error> {
        match pem.is_empty() {
            true => Ok(()),
            false => check_pem(pem, self.kind.label()),
        }
    }

    /// Hold `pem`, which [`check_in_force`](Self::check_in_force) passed,
    /// whatever Read_Only reads: the server's at its start or, for the
    /// signing request, after an activation, not a peer's write.
    pub(crate) fn set_in_force(&mut self, pem: &[u8]) {
        self.file.set_data(pem.to_vec());
    }

    /// Say whether a write to a File of this File's port can take effect
    /// now, which Read_Only follows. The signing request's File stays
    /// read-only.
    pub(crate) fn set_port_takes_changes(&mut self, takes: bool) {
        let writable = takes && self.kind != CertificateKind::SigningRequest;
        self.file.set_read_only(!writable);
    }

    /// Make `write`, for the database, which has checked the change token
    /// against this File's port: see the module docs for what is taken.
    /// The position written at, for a stream write. A refusal changes
    /// nothing, and so does a File_Size equal to the File's.
    ///
    /// # Errors
    ///
    /// - SERVICES / FILE_ACCESS_DENIED or PROPERTY / WRITE_ACCESS_DENIED
    ///   for a File that reads Read_Only TRUE;
    /// - SERVICES / INVALID_FILE_START_POSITION for a stream write that
    ///   does not start at the File's first octet;
    /// - OBJECT / FILE_FULL for more than [`MAX_CERTIFICATE_FILE_OCTETS`],
    ///   judged before the octets are copied;
    /// - SECURITY / CERTIFICATE_MALFORMED for octets that are not one PEM
    ///   certificate block, or that are fewer than the File holds;
    /// - PROPERTY / VALUE_OUT_OF_RANGE for a File_Size other than 0.
    pub(crate) fn write(&mut self, write: ScCertificateWrite<'_>) -> Result<u64, Error> {
        let held = self.file.data().len();
        match write {
            _ if self.file.read_only() => Err(write.denied()),
            ScCertificateWrite::Stream { start, data } => {
                let first = match start {
                    FileWriteStart::At(position) => position == 0,
                    FileWriteStart::Append => held == 0,
                };
                if !first {
                    return Err(services_error(ErrorCode::INVALID_FILE_START_POSITION));
                }
                if data.len() > MAX_CERTIFICATE_FILE_OCTETS {
                    return Err(Error::protocol(ErrorClass::OBJECT, ErrorCode::FILE_FULL));
                }
                if data.len() < held || !is_one_pem_block(data, self.kind.label()) {
                    return Err(Error::protocol(
                        ErrorClass::SECURITY,
                        ErrorCode::CERTIFICATE_MALFORMED,
                    ));
                }
                self.file.set_data(data.to_vec());
                Ok(0)
            }
            ScCertificateWrite::Size(size) if size == held as u64 => Ok(0),
            ScCertificateWrite::Size(0) => {
                self.file.set_data(Vec::new());
                Ok(0)
            }
            ScCertificateWrite::Size(_) => Err(common::value_out_of_range_error()),
        }
    }
}

impl ScCertificateWrite<'_> {
    /// The refusal of this write where nothing allows it: FILE_ACCESS_DENIED
    /// for a stream write, WRITE_ACCESS_DENIED for a write of File_Size.
    pub(crate) fn denied(&self) -> Error {
        match self {
            Self::Stream { .. } => services_error(ErrorCode::FILE_ACCESS_DENIED),
            Self::Size(_) => common::write_access_denied_error(),
        }
    }
}

fn services_error(code: ErrorCode) -> Error {
    Error::protocol(ErrorClass::SERVICES, code)
}

/// Refuse anything but one PEM block labelled `label`, in ASCII, of at most
/// [`MAX_CERTIFICATE_FILE_OCTETS`]: a private key, a second certificate or
/// stray text can't reach a File peers read.
fn check_pem(pem: &[u8], label: &str) -> Result<(), Error> {
    let refused = |why: &'static str| Error::InvalidConfig(Refusal::new(why));
    if pem.len() > MAX_CERTIFICATE_FILE_OCTETS {
        return Err(refused("a BACnet/SC certificate File holds at most 64 KiB"));
    }
    if !pem.is_ascii() {
        return Err(refused("a BACnet/SC certificate File holds PEM text"));
    }
    if !is_one_pem_block(pem, label) {
        return Err(refused(
            "a BACnet/SC certificate File holds one PEM certificate or signing request \
             and nothing else",
        ));
    }
    Ok(())
}

impl FileStorage for CertificateFile {
    fn read_stream(&self, start: u64, count: u64) -> Result<FileStreamRead, Error> {
        self.file.read_stream(start, count)
    }

    fn read_records(&self, start: u64, count: u64) -> Result<FileRecordRead, Error> {
        self.file.read_records(start, count)
    }
    // The writes keep the trait's refusal, FILE_ACCESS_DENIED: a write
    // comes through `CertificateFile::write` or not at all.
}

impl BACnetObject for CertificateFile {
    crate::traits::no_event_standing!();

    fn object_identifier(&self) -> ObjectIdentifier {
        self.file.object_identifier()
    }

    fn object_name(&self) -> &str {
        self.file.object_name()
    }

    fn read_property(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        self.file.read_property(property, array_index)
    }

    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        _value: PropertyValue,
        _priority: Option<u8>,
    ) -> Result<(), Error> {
        crate::property_metadata::check_write_array_index(&*self, property, array_index)?;
        Err(common::unhandled_write_error(
            &self.property_metadata(),
            property,
        ))
    }

    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        // File_Size is the one row a write changes, on a File that takes
        // writes, and then only through the port's token.
        let writable = !self.file.read_only();
        Cow::Owned(
            self.file
                .property_metadata()
                .iter()
                .map(|row| PropertyMetadata {
                    write_capability: match row.property_identifier {
                        PropertyIdentifier::FILE_SIZE if writable => row.write_capability,
                        _ => PropertyWriteCapability::ReadOnly,
                    },
                    ..*row
                })
                .collect(),
        )
    }

    fn file_storage(&self) -> Option<&dyn FileStorage> {
        Some(self)
    }

    // No `file_storage_mut` and no `file_configuration_mut`: see the
    // module docs.

    fn timed(&mut self) -> Option<&mut dyn crate::traits::Timed> {
        Some(self)
    }
}

/// Modification_Date follows the database's clock, as any File's does.
impl crate::traits::Timed for CertificateFile {
    fn bind_clocks(&mut self, clocks: &crate::traits::Clocks) {
        crate::traits::Timed::bind_clocks(&mut self.file, clocks);
    }
}

/// Whether `object` is a certificate File of an SC port.
pub(crate) fn is_certificate_file(object: &(dyn BACnetObject + 'static)) -> bool {
    as_certificate_file(object).is_some()
}

/// `object` as the certificate File of an SC port it is, if it is one.
pub(crate) fn as_certificate_file<'a>(
    object: &'a (dyn BACnetObject + 'static),
) -> Option<&'a CertificateFile> {
    if object.object_identifier().object_type() != ObjectType::FILE {
        return None;
    }
    object
        .as_stored_any(crate::traits::ObjectStorageAccess(()))
        .downcast_ref()
}
