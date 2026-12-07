//! The File objects a BACnet/SC port names for its certificates (#2852).
//!
//! Addendum 135-2020cc has an SC port name a File for its operational
//! certificate, two for its issuers and one for its certificate signing
//! request (Clauses 12.56.Y24 to Y26). The server creates them when it
//! publishes the port at claim 24 and later. Until the writable phase
//! lands they refuse every change: a property write is WRITE_ACCESS_DENIED,
//! and Read_Only reads TRUE, so AtomicWriteFile is FILE_ACCESS_DENIED.
//! The database won't remove or replace one while it is served either.
//!
//! A File holds public material only: one PEM block, a certificate or a
//! signing request, never a key, and no more than 64 KiB.

use crate::prelude::*;
use alloc::borrow::Cow;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::error::{Error, Refusal};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use crate::common;
use crate::file::{FileObject, FileRecordRead, FileStorage, FileStreamRead};
use crate::property_metadata::{PropertyMetadata, PropertyWriteCapability};
use crate::traits::BACnetObject;

/// The most a certificate File holds, in octets: room for one ML-DSA-87
/// certificate in PEM (about 11 kB) several times over (design note §7.4).
pub const MAX_CERTIFICATE_FILE_OCTETS: usize = 64 * 1024;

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

/// One certificate File of a BACnet/SC port: a stream-access File that
/// refuses every change. See the module docs.
pub(crate) struct CertificateFile(FileObject);

impl CertificateFile {
    /// The File `instance` of the port named `port`, holding `pem` (empty
    /// when `None`).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] for PEM text that is not exactly one block
    /// of the kind's label within [`MAX_CERTIFICATE_FILE_OCTETS`].
    pub(crate) fn new(
        instance: u32,
        port: &str,
        kind: CertificateKind,
        pem: Option<&[u8]>,
    ) -> Result<Self, Error> {
        let mut file = FileObject::new(instance, kind.name(port), "application/x-pem-file")?;
        file.set_max_file_size(MAX_CERTIFICATE_FILE_OCTETS as u64);
        if let Some(pem) = pem {
            check_pem(pem, kind.label())?;
            file.set_data(pem.to_vec());
        }
        file.set_read_only(true);
        Ok(Self(file))
    }
}

/// Refuse anything but one PEM block labelled `label`, in ASCII, of at most
/// [`MAX_CERTIFICATE_FILE_OCTETS`]: a private key, a second certificate or
/// stray text can't reach a File peers read.
fn check_pem(pem: &[u8], label: &str) -> Result<(), Error> {
    let refused = |why: &'static str| Error::InvalidConfig(Refusal::new(why));
    if pem.len() > MAX_CERTIFICATE_FILE_OCTETS {
        return Err(refused("a BACnet/SC certificate File holds at most 64 KiB"));
    }
    let text = core::str::from_utf8(pem)
        .ok()
        .filter(|text| text.is_ascii())
        .ok_or_else(|| refused("a BACnet/SC certificate File holds PEM text"))?;
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let base64 = |line: &&str| {
        line.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    };
    let one_block = match lines.as_slice() {
        [first, body @ .., last] => {
            *first == begin && *last == end && !body.is_empty() && body.iter().all(base64)
        }
        _ => false,
    };
    if !one_block {
        return Err(refused(
            "a BACnet/SC certificate File holds one PEM certificate or signing request \
             and nothing else",
        ));
    }
    Ok(())
}

impl FileStorage for CertificateFile {
    fn read_stream(&self, start: u64, count: u64) -> Result<FileStreamRead, Error> {
        self.0.read_stream(start, count)
    }

    fn read_records(&self, start: u64, count: u64) -> Result<FileRecordRead, Error> {
        self.0.read_records(start, count)
    }
    // The writes keep the trait's refusal, FILE_ACCESS_DENIED.
}

impl BACnetObject for CertificateFile {
    crate::traits::no_event_standing!();

    fn object_identifier(&self) -> ObjectIdentifier {
        self.0.object_identifier()
    }

    fn object_name(&self) -> &str {
        self.0.object_name()
    }

    fn read_property(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        self.0.read_property(property, array_index)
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
        Cow::Owned(
            self.0
                .property_metadata()
                .iter()
                .map(|row| PropertyMetadata {
                    write_capability: PropertyWriteCapability::ReadOnly,
                    ..*row
                })
                .collect(),
        )
    }

    fn file_storage(&self) -> Option<&dyn FileStorage> {
        Some(self)
    }
}

/// Whether `object` is a certificate File of an SC port.
pub(crate) fn is_certificate_file(object: &(dyn BACnetObject + 'static)) -> bool {
    object.object_identifier().object_type() == ObjectType::FILE
        && object
            .as_stored_any(crate::traits::ObjectStorageAccess(()))
            .is::<CertificateFile>()
}
