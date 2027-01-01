//! A BACnet/SC port's certificates on another device (#2852, design note
//! §6.6 and §8): put a certificate in one of the port's Files, have the
//! device judge what waits, then put it in force. Each step is its own
//! [`Device`](crate::Device) call, so a front end shows what each one did
//! before the next:
//!
//! 1. [`Device::sc_port`](crate::Device::sc_port) reads the port: that it
//!    is a BACnet/SC port, and which File holds each of its certificates
//!    ([`ScPortFiles`]), as the device names them;
//! 2. `Device::stage_sc_certificate`, with the `sc-tls` feature, checks a
//!    certificate before anything is sent (`check_certificate`, with that
//!    feature too), then writes File_Size 0 to the slot's File
//!    and the certificate from its start, as the device takes a certificate
//!    only whole into an empty File; the change waits;
//! 3. [`Device::validate_sc_port`](crate::Device::validate_sc_port) writes
//!    VALIDATE_CHANGES to the port's Command and reads the verdict
//!    ([`Verdict`]), which changes nothing;
//! 4. [`Device::activate_changes`](crate::Device::activate_changes) sends
//!    ReinitializeDevice ACTIVATE_CHANGES: the device puts every change
//!    waiting on its ports in force, and a BACnet/SC port then drops its
//!    connections and connects again under what it now runs. A client that
//!    reaches the device through that port's hub, or through the device's
//!    own hub, loses it until it does. Nothing on the client's side can
//!    undo an activation, so no call runs to it on its own.
//!
//! A device refuses each write and the activation unless its own policy
//! allows the change for this client (Clause 12.56 as Addendum 135-2020cc
//! amends it; a device of this stack denies by default). A refusal comes
//! back as [`OpsError::Refused`], with nothing
//! changed. The writes go as every write does: to the place a following
//! handle holds, never elsewhere, and never twice.

use std::fmt;

use bacnet_types::enums::{NetworkType, ObjectType, PropertyIdentifier};
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use crate::device::DeviceAddress;
use crate::error::OpsError;
use crate::format::{PropertyError, RawRow, decode_all};
use crate::label::{kebab, object_label};

pub use bacnet_ops_core::format::sc_port::Verdict;

/// One of a BACnet/SC port's certificate Files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CertificateSlot {
    /// Operational_Certificate_File: the port's own certificate, for the
    /// key the device holds.
    Operational,
    /// Issuer_Certificate_Files element 1: a CA certificate the port
    /// trusts.
    FirstIssuer,
    /// Issuer_Certificate_Files element 2: the other CA certificate.
    SecondIssuer,
}

impl CertificateSlot {
    /// Every slot, in the order the port names them.
    pub const ALL: [Self; 3] = [Self::Operational, Self::FirstIssuer, Self::SecondIssuer];

    /// Whether it holds a CA certificate.
    pub const fn is_issuer(self) -> bool {
        !matches!(self, Self::Operational)
    }

    /// The port's property naming its File, and the array element.
    pub const fn property(self) -> (PropertyIdentifier, Option<u32>) {
        match self {
            Self::Operational => (PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE, None),
            Self::FirstIssuer => (PropertyIdentifier::ISSUER_CERTIFICATE_FILES, Some(1)),
            Self::SecondIssuer => (PropertyIdentifier::ISSUER_CERTIFICATE_FILES, Some(2)),
        }
    }

    /// How a front end names it: `operational`, `issuer-1` or `issuer-2`,
    /// which [`FromStr`](std::str::FromStr) reads back.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Operational => "operational",
            Self::FirstIssuer => "issuer-1",
            Self::SecondIssuer => "issuer-2",
        }
    }
}

impl fmt::Display for CertificateSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl std::str::FromStr for CertificateSlot {
    type Err = OpsError;

    fn from_str(text: &str) -> Result<Self, OpsError> {
        let wanted = text.trim().to_ascii_lowercase();
        (Self::ALL.into_iter().find(|slot| slot.name() == wanted)).ok_or_else(|| {
            OpsError::parse(
                "certificate slot",
                text,
                "a slot is operational, issuer-1 or issuer-2".into(),
            )
        })
    }
}

/// A BACnet/SC port as [`Device::sc_port`](crate::Device::sc_port) read it:
/// the Files its certificates are in, as the device names them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScPortFiles {
    /// Where the device answered.
    pub device: DeviceAddress,
    /// The Network Port.
    pub port: ObjectIdentifier,
    /// The File each [`CertificateSlot`] is in, in [`CertificateSlot::ALL`]
    /// order.
    pub certificates: [ObjectIdentifier; 3],
    /// The File the port's signing request is in, when it names one.
    pub signing_request: Option<ObjectIdentifier>,
    /// Whether changes wait on the port, when it says.
    pub changes_pending: Option<bool>,
}

impl ScPortFiles {
    /// What [`Device::sc_port`](crate::Device::sc_port) reads of a Network
    /// Port, in one request: its Network_Type, the properties naming its
    /// certificate Files and its signing request's File, and
    /// Changes_Pending. A front end that reads them itself, over a
    /// [`Reader`](crate::raw::Reader), reads these and decodes them with
    /// [`from_rows`](Self::from_rows).
    pub const PROPERTIES: [PropertyIdentifier; 5] = [
        PropertyIdentifier::NETWORK_TYPE,
        PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE,
        PropertyIdentifier::ISSUER_CERTIFICATE_FILES,
        PropertyIdentifier::CERTIFICATE_SIGNING_REQUEST_FILE,
        PropertyIdentifier::CHANGES_PENDING,
    ];

    /// `port` as `rows`, its answer to [`PROPERTIES`](Self::PROPERTIES) at
    /// `device`, says it is: what [`Device::sc_port`](crate::Device::sc_port)
    /// returns from its read. Sends nothing.
    ///
    /// # Errors
    ///
    /// [`OpsError::ScPort`] with [`ScPortFault::NotScPort`] for a Network_Type
    /// other than SECURE_CONNECT, and [`ScPortFault::NoCertificateFiles`]
    /// when the port names no File for a certificate, which the device's
    /// Error or Reject for one of those properties says; the device's
    /// refusal of Network_Type as [`OpsError::Refused`], and an Abort that
    /// ended the read of Network_Type or of a certificate File's property
    /// the same way, since an Abort never says the port lacks it (#3117).
    /// That Abort comes back whatever the other rows say, an Error for
    /// another of them included. A Network_Type that is missing or doesn't
    /// decode comes back as [`OpsError::Client`].
    pub fn from_rows(
        device: DeviceAddress,
        port: ObjectIdentifier,
        rows: &[RawRow],
    ) -> Result<Self, OpsError> {
        let value = |property: PropertyIdentifier| {
            let row = rows.iter().find(|(p, _)| *p == property);
            row.map(|(_, value)| value.as_ref())
        };
        let values = |property: PropertyIdentifier| match value(property) {
            Some(Ok(octets)) => decode_all(octets),
            _ => None,
        };
        // An Abort that ended a row this decides by is never the port's
        // answer, so it comes first, whichever row it ended and whatever
        // the others say (#3117).
        let decides = [
            PropertyIdentifier::NETWORK_TYPE,
            PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE,
            PropertyIdentifier::ISSUER_CERTIFICATE_FILES,
        ];
        let aborted = decides
            .into_iter()
            .find_map(|property| match value(property) {
                Some(Err(PropertyError::Remote(error @ RemoteError::Abort { .. }))) => Some(*error),
                _ => None,
            });
        if let Some(error) = aborted {
            return Err(OpsError::Refused {
                device,
                error,
                detail: None,
            });
        }
        let undecoded = || OpsError::Client(Error::decoding(0, "network-type"));
        let network_type = match value(PropertyIdentifier::NETWORK_TYPE) {
            Some(Ok(octets)) => match decode_all(octets).as_deref() {
                Some([PropertyValue::Enumerated(kind)]) => NetworkType::from_raw(*kind),
                _ => return Err(undecoded()),
            },
            Some(Err(PropertyError::Remote(error))) => {
                return Err(OpsError::Refused {
                    device,
                    error: *error,
                    detail: None,
                });
            }
            _ => return Err(undecoded()),
        };
        if network_type != NetworkType::SECURE_CONNECT {
            return Err(OpsError::ScPort(ScPortFault::NotScPort {
                port,
                network_type: Some(network_type),
            }));
        }
        let none = |property| OpsError::ScPort(ScPortFault::NoCertificateFiles { port, property });
        let files = |property| match values(property).as_deref() {
            Some(files) if !files.is_empty() => Ok(files.iter().map(file).collect::<Vec<_>>()),
            _ => Err(none(property)),
        };
        let operational = files(PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE)?;
        let issuers = files(PropertyIdentifier::ISSUER_CERTIFICATE_FILES)?;
        let (&[Some(operational)], &[Some(first), Some(second)]) =
            (operational.as_slice(), issuers.as_slice())
        else {
            let property = match operational.as_slice() {
                [Some(_)] => PropertyIdentifier::ISSUER_CERTIFICATE_FILES,
                _ => PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE,
            };
            return Err(none(property));
        };
        let signing_request =
            match values(PropertyIdentifier::CERTIFICATE_SIGNING_REQUEST_FILE).as_deref() {
                Some([value]) => file(value),
                _ => None,
            };
        let changes_pending = match values(PropertyIdentifier::CHANGES_PENDING).as_deref() {
            Some([PropertyValue::Boolean(pending)]) => Some(*pending),
            _ => None,
        };
        Ok(Self {
            device,
            port,
            certificates: [operational, first, second],
            signing_request,
            changes_pending,
        })
    }

    /// The File `slot` is in.
    pub fn file(&self, slot: CertificateSlot) -> ObjectIdentifier {
        let [operational, first, second] = self.certificates;
        match slot {
            CertificateSlot::Operational => operational,
            CertificateSlot::FirstIssuer => first,
            CertificateSlot::SecondIssuer => second,
        }
    }
}

/// A port's File as one of its values names it: `None` for anything but a
/// File's identifier.
fn file(value: &PropertyValue) -> Option<ObjectIdentifier> {
    match value {
        PropertyValue::ObjectIdentifier(file) if file.object_type() == ObjectType::FILE => {
            Some(*file)
        }
        _ => None,
    }
}

/// A certificate a device took into one of its port's Files
/// (`Device::stage_sc_certificate`, with the `sc-tls` feature).
/// It waits on the port until an activation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Staged {
    /// Where it went.
    pub device: DeviceAddress,
    /// The Network Port.
    pub port: ObjectIdentifier,
    /// The slot.
    pub slot: CertificateSlot,
    /// The File it went into.
    pub file: ObjectIdentifier,
    /// The certificate's SHA-256 fingerprint: the digest of its DER, as
    /// `openssl x509 -fingerprint -sha256` prints it. A log or an audit
    /// record names the certificate by it.
    pub sha256: [u8; 32],
    /// How many octets of PEM text went.
    pub octets: usize,
}

/// What a device said of the changes waiting on a BACnet/SC port
/// ([`Device::validate_sc_port`](crate::Device::validate_sc_port)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Validation {
    /// Where it answered.
    pub device: DeviceAddress,
    /// The Network Port.
    pub port: ObjectIdentifier,
    /// Its Command_Validation_Result after the VALIDATE_CHANGES.
    pub verdict: Verdict,
}

/// Why a step on a BACnet/SC port's certificates failed, other than a
/// device's refusal or silence ([`OpsError::ScPort`]).
#[derive(Debug)]
#[non_exhaustive]
pub enum ScPortFault {
    /// The object is not a BACnet/SC Network Port with certificate Files:
    /// another object type (nothing sent), or a Network_Type other than
    /// SECURE_CONNECT (the value read), as a device claiming a revision
    /// before 24 reports a vendor's for its BACnet/SC port. Only the read
    /// was sent.
    NotScPort {
        /// The object.
        port: ObjectIdentifier,
        /// Its Network_Type, for a Network Port.
        network_type: Option<NetworkType>,
    },
    /// The port names no File for a certificate: a device that claims a
    /// protocol revision before 24, or doesn't serve the property. Only the
    /// read was sent.
    NoCertificateFiles {
        /// The Network Port.
        port: ObjectIdentifier,
        /// The property that named none.
        property: PropertyIdentifier,
    },
    /// The input isn't a certificate `slot` takes; nothing was sent.
    NotACertificate {
        /// The slot it was for.
        slot: CertificateSlot,
        /// Why.
        reason: &'static str,
    },
    /// The port's Files were read at another address than the handle
    /// sends to now, as when a following handle's device has moved since:
    /// they may not be that device's. Nothing was sent; read the port
    /// again.
    OtherDevice {
        /// Where the port was read.
        read_at: DeviceAddress,
        /// Where the handle sends now.
        sends_to: DeviceAddress,
    },
    /// The certificate's AtomicWriteFile could not go to the device as the
    /// client stands, in one APDU or in segments both sides take
    /// ([`BACnetClient::check_request_size`](bacnet_client::client::BACnetClient::check_request_size)).
    /// Nothing was sent, so the File is as it was.
    Unsendable {
        /// The slot.
        slot: CertificateSlot,
        /// Its File.
        file: ObjectIdentifier,
        /// Why it could not go.
        source: Box<OpsError>,
    },
    /// The device took File_Size 0, and then refused the certificate's
    /// write with its Error or Reject, or that write never went: it was held
    /// back from the requests kept [`together`](crate::Device::together),
    /// another address claimed the handle's instance since File_Size 0
    /// ([`OpsError::Ambiguous`], #3268), the device there announced itself as
    /// another one ([`OpsError::NotConfirmed`]), or there was no turn or way
    /// to it any more. The File is empty, and the port's validation fails
    /// until it holds a certificate again. Nothing is in force until an
    /// activation.
    Emptied {
        /// The slot.
        slot: CertificateSlot,
        /// Its File.
        file: ObjectIdentifier,
        /// The write's failure.
        source: Box<OpsError>,
    },
    /// A request to the slot's File ended without the device's Error or
    /// Reject: no answer (a timeout, a link or router failure, the client
    /// stopping), an Abort, which the client may build itself once the
    /// device has done the request, or a failure here before it went. So
    /// whether the device carried it out is not known. The File may be
    /// empty, and the port's validation fails while it is: stage the
    /// certificate again.
    MayBeEmpty {
        /// The slot.
        slot: CertificateSlot,
        /// Its File.
        file: ObjectIdentifier,
        /// Whether the device took File_Size 0 first, so that the File is
        /// empty or holds the certificate; `false` when File_Size 0 itself
        /// wasn't confirmed, so that it is empty or holds what it held.
        emptied: bool,
        /// The failure.
        source: Box<OpsError>,
    },
    /// The device took VALIDATE_CHANGES, and then reading
    /// Command_Validation_Result failed.
    VerdictUnread {
        /// The Network Port.
        port: ObjectIdentifier,
        /// The read's failure.
        source: Box<OpsError>,
    },
}

impl ScPortFault {
    /// The request's failure underneath, when there was one: a step the
    /// client could not send, or one that failed after a step the device
    /// acknowledged.
    pub fn source(&self) -> Option<&OpsError> {
        match self {
            Self::Unsendable { source, .. }
            | Self::Emptied { source, .. }
            | Self::MayBeEmpty { source, .. }
            | Self::VerdictUnread { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl fmt::Display for ScPortFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotScPort {
                port,
                network_type: Some(kind),
            } => write!(
                f,
                "{} is not a BACnet/SC port of protocol revision 24 or later: its network-type \
                 is {}",
                object_label(*port),
                kebab(*kind)
            ),
            Self::NotScPort { port, .. } => {
                write!(f, "{} is not a network port", object_label(*port))
            }
            Self::NoCertificateFiles { port, property } => write!(
                f,
                "{} names no certificate file in {} (a device at protocol revision 24 or later \
                 does)",
                object_label(*port),
                kebab(*property)
            ),
            Self::NotACertificate { slot, reason } => {
                write!(
                    f,
                    "not sent: not a certificate for the {slot} slot: {reason}"
                )
            }
            Self::OtherDevice { read_at, sends_to } => write!(
                f,
                "not sent: the port was read at {read_at}, but the device is now at {sends_to}; \
                 read the port again"
            ),
            Self::Unsendable { slot, file, source } => write!(
                f,
                "not sent: the certificate's write to {} ({slot}) could not go: {source}; the \
                 file is as it was",
                object_label(*file)
            ),
            Self::Emptied { slot, file, source } => write!(
                f,
                "{} ({slot}) was emptied, then the certificate's write failed: {source}; \
                 it stays empty until a certificate is staged again",
                object_label(*file)
            ),
            Self::MayBeEmpty {
                slot,
                file,
                emptied,
                source,
            } => {
                let step = match emptied {
                    true => "it was emptied, then the certificate's write was not confirmed",
                    false => "file-size 0 was not confirmed",
                };
                write!(
                    f,
                    "{} ({slot}): {step}: {source}; the file may be empty: stage the \
                     certificate again",
                    object_label(*file)
                )
            }
            Self::VerdictUnread { port, source } => write!(
                f,
                "{} took validate-changes, but reading command-validation-result failed: {source}",
                object_label(*port)
            ),
        }
    }
}

/// Check `pem` as a certificate for `slot` before anything is sent: one
/// PEM block labelled CERTIFICATE and nothing else, of at most 64 KiB
/// ([`is_one_pem_block`](bacnet_types::sc_port::is_one_pem_block)), that
/// the TLS library reads as an X.509 certificate
/// ([`is_port_certificate`](bacnet_transport::sc_tls::is_port_certificate)).
/// A private key, a signing request, a chain of several certificates and
/// DER all fail. Then the kind its basic constraints state
/// ([`ScInspectedCertificate::ca`](bacnet_transport::sc_tls::inspection::ScInspectedCertificate::ca)):
/// an issuer slot takes a certificate marked as a CA's, and the
/// operational slot one that isn't, as TLS refuses a CA's certificate as a
/// peer's own. Its SHA-256 fingerprint comes back.
///
/// It guards against slips, and is not the device's judgement: whether the
/// key is the device's, the chain verifies and the dates hold is the
/// verdict [`Device::validate_sc_port`](crate::Device::validate_sc_port)
/// reads.
///
/// # Errors
///
/// [`ScPortFault::NotACertificate`] saying why.
#[cfg(feature = "sc-tls")]
#[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
pub fn check_certificate(slot: CertificateSlot, pem: &[u8]) -> Result<[u8; 32], ScPortFault> {
    use bacnet_transport::sc_tls::inspection::{self, ScBasicConstraints::*};
    use bacnet_transport::sc_tls::{certificate_sha256, is_port_certificate};
    let refused = |reason| ScPortFault::NotACertificate { slot, reason };
    if !bacnet_types::sc_port::is_one_pem_block(pem, "CERTIFICATE") {
        return Err(refused(
            "a certificate file holds one PEM block labelled CERTIFICATE and nothing else, \
             of at most 64 KiB",
        ));
    }
    let unread = "the TLS library does not read it as an X.509 certificate";
    let (true, Some(sha256)) = (is_port_certificate(pem), certificate_sha256(pem)) else {
        return Err(refused(unread));
    };
    // Its dates are not looked at, so any time will do.
    let report =
        inspection::inspect_sc_pem(pem, None, None, Some(0)).map_err(|_| refused(unread))?;
    let ca = (report.certificates.first()).map(|certificate| certificate.ca);
    match (slot.is_issuer(), ca) {
        (true, Some(Ca)) | (false, Some(NotCa | Absent)) => Ok(sha256),
        (true, Some(Absent)) => Err(refused(
            "it has no basic constraints extension, so it is not marked a CA's certificate, \
             which an issuer slot holds",
        )),
        (true, Some(NotCa)) => Err(refused(
            "its basic constraints do not mark it a CA's certificate, which an issuer slot holds",
        )),
        (false, Some(Ca)) => Err(refused(
            "its basic constraints mark it a CA's certificate; the operational slot holds the \
             port's own",
        )),
        (_, Some(TooManyExtensions)) => Err(refused(
            "it has more than 64 extensions, more than the check reads",
        )),
        (_, Some(Unreadable)) => Err(refused(
            "its basic constraints extension is repeated or does not parse",
        )),
        (_, _) => Err(refused(unread)),
    }
}

/// `object` as a Network Port's identifier, or why it is not one.
pub(crate) fn network_port(object: ObjectIdentifier) -> Result<ObjectIdentifier, OpsError> {
    match object.object_type() == ObjectType::NETWORK_PORT {
        true => Ok(object),
        false => Err(OpsError::ScPort(ScPortFault::NotScPort {
            port: object,
            network_type: None,
        })),
    }
}

#[cfg(test)]
#[path = "sc_port_tests.rs"]
mod tests;
