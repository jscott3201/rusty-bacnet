//! Which Files a device's BACnet/SC ports keep their certificates in
//! (#3117), so that a write that empties or rewrites one is for a person
//! only.
//!
//! The tier table judges a write by object type and property alone, so it
//! can't tell a File holding a port's certificate from any other File.
//! File_Size 0 on one empties a certificate staged or waiting there: the
//! running link keeps going until an activation, but the port's next
//! validation can fail, and another person's stage is undone. So before a
//! File's File_Size is judged ([`reached`]), the desk learns which Files
//! the device's Network Ports name ([`CertFiles`]): its Object_List, then
//! each Network Port's [`ScPortFiles::PROPERTIES`], decoded as
//! [`Device::sc_port`](bacnet_ops::Device::sc_port) decodes them. A write
//! to one of those Files is for a person only
//! ([`Reach::PersonOnly`](super::tiers::Reach::PersonOnly), at T3); a write
//! to any other File keeps the table's tier. The CLI's `file-write`, an
//! AtomicWriteFile, and its `delete-object` of a File (#3130) ask the same
//! ([`judged`]).
//!
//! It fails closed: when the Files can't be learned (the device silent, an
//! Abort, a read too long even in segments, a BACnet/SC port that names
//! none, as a device at a revision before 24 may not, an Object_List or a
//! reference that doesn't decode), the write is for a person only too, and
//! its reason says the tool couldn't learn whether the File holds a
//! certificate. A device with no Network Port, or with none of BACnet/SC,
//! names none. An Abort never counts as the device's answer, for the whole
//! read or for one property's row of it. A File one port names is known to
//! be named whatever became of another port's read ([`Unlearned::named`]).
//!
//! What a device names is kept for the session, per device as the ledger
//! keys it (its instance at its address, so a device re-addressed, or
//! another device at the address, is read again). When the tool itself
//! writes a property of a Network Port that the read reads
//! ([`changes_references`]) or reinitializes the device, the device is
//! read again before its next File write, and the Files it named before
//! stay for a person only beside those it names now: a write pending
//! until an activation, or one the device reads back before it takes it,
//! leaves both the old File and the new one holding a certificate that
//! matters, so what the session knew only ever adds Files a person must
//! write. A read that was out across such a change is kept the same way,
//! stale: the Files it saw stay, and the device is read again before its
//! next File write. A change made another way (another client, another
//! session, the device's own console) between the read and a write is not
//! seen.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use bacnet_client::client::BACnetClient;
use bacnet_ops::client::Wanted;
use bacnet_ops::format::{PropertyError, RawRow, decode_all};
use bacnet_ops::limits::RequestLimits;
use bacnet_ops::raw::{Halt, Reader, failed_locally, timed_out, unreachable};
use bacnet_ops::sc_port::{ScPortFault, ScPortFiles};
use bacnet_ops::{DeviceAddress, OpsError};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{AbortReason, ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::sync::MutexExt;
use bytes::Bytes;

/// Why a write that reaches a File is for a person only when a BACnet/SC
/// port of its device names the File for a certificate or its signing
/// request.
pub const CERTIFICATE_FILE: &str = "a BACnet/SC port of this device keeps a certificate, or its \
     signing request, in this File: changing its contents can empty a certificate staged or \
     waiting there, which fails the port's next validation or undoes another person's stage";

/// Why a File's write is for a person only when the Files its device's
/// ports name couldn't be learned, and what stopped it.
macro_rules! unlearned {
    ($why:literal) => {
        concat!(
            "the tool could not learn whether this File holds a BACnet/SC port's certificate (",
            $why,
            "), so it is treated as one"
        )
    };
}

/// The device didn't answer, or the way to it failed.
pub const SILENT: &str = unlearned!("the device didn't answer the read of its Network Ports");
/// The read ended in an Abort, which is never the device's answer.
pub const ABORTED: &str = unlearned!("the read of its Network Ports ended in an Abort");
/// The read, or its answer, was too long for the device or the way to it,
/// even in segments or one property at a time.
pub const TOO_LONG: &str = unlearned!(
    "the read of its Network Ports was too long for the device or the way to it, even in segments"
);
/// A BACnet/SC port doesn't name all its certificate Files.
pub const UNNAMED: &str = unlearned!(
    "a BACnet/SC port of the device doesn't name all its certificate Files, as a device at a \
     revision before 24 may not"
);
/// A Network Port's network type is a vendor's.
pub const VENDOR_TYPE: &str =
    unlearned!("a Network Port of the device has a vendor's network type, which may be BACnet/SC");
/// The device refused the read with its Error or Reject.
pub const REFUSED: &str = unlearned!("the device refused the read of its Network Ports");
/// An element-by-element Object_List read stopped partway.
pub const PARTIAL_LIST: &str = unlearned!("its Object_List could be read only in part");
/// The client couldn't send the read.
pub const UNSENT: &str = unlearned!("the read of its Network Ports couldn't be sent");
/// A Network Port's Network_Type was missing or didn't decode.
pub const UNDECODED: &str = unlearned!("a Network Port's network type didn't decode");
/// The Object_List didn't decode whole, or holds no Device object.
pub const ODD_LIST: &str =
    unlearned!("its Object_List didn't decode whole, or leaves out its Device object");
/// A port's reference to its signing request's File was missing from the
/// answer, didn't decode or names an object that isn't a File.
pub const ODD_REQUEST: &str = unlearned!(
    "a Network Port's reference to its signing request's File didn't decode, or names no File"
);
/// Any other failure of the read.
pub const FAILED: &str = unlearned!("the read of its Network Ports failed");
/// A ledger entry kept without an address, so there is nowhere to read.
pub const UNADDRESSED: &str = unlearned!("the ledger entry keeps no address to read the device at");

/// Whether a write to `property` of an object of `object_type` reaches a
/// File's contents, so that its tier waits on the port references: a
/// File's File_Size. A File's data goes by AtomicWriteFile, which the CLI's
/// `file-write` judges the same way.
pub fn reached(object_type: ObjectType, property: PropertyIdentifier) -> bool {
    object_type == ObjectType::FILE && property == PropertyIdentifier::FILE_SIZE
}

/// Whether a write to `property` of an object of `object_type` may change
/// which Files a port names: a Network Port's property among those the
/// read reads. One sent through the tool drops what it knows of the
/// device ([`CertFiles::forget`]).
pub fn changes_references(object_type: ObjectType, property: PropertyIdentifier) -> bool {
    object_type == ObjectType::NETWORK_PORT && ScPortFiles::PROPERTIES.contains(&property)
}

/// Which Files a device names, not all learned: a read of its Network
/// Ports that failed, or answered with less than it was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unlearned {
    /// Why, one of this module's reasons: the first, when several parts
    /// of the read failed.
    pub why: &'static str,
    /// The Files the ports were read to name all the same.
    pub named: Vec<ObjectIdentifier>,
}

/// A read that learned nothing, for this reason.
impl From<&'static str> for Unlearned {
    fn from(why: &'static str) -> Self {
        Self {
            why,
            named: Vec::new(),
        }
    }
}

/// Why a write that reaches `file`, or its deletion, is for a person only,
/// given what its device's ports `named`: [`CERTIFICATE_FILE`] for a File
/// they name, also when others couldn't be learned; the reason they
/// couldn't be for any other File then; and `None` for a File they don't
/// name.
pub fn judged(
    file: ObjectIdentifier,
    named: Result<&[ObjectIdentifier], &Unlearned>,
) -> Option<&'static str> {
    let (files, why) = match named {
        Ok(files) => (files, None),
        Err(unlearned) => (&unlearned.named[..], Some(unlearned.why)),
    };
    if files.contains(&file) {
        return Some(CERTIFICATE_FILE);
    }
    why
}

/// The Files the device at `address` (instance `device`, or by the
/// wildcard instance when it isn't known) names for its BACnet/SC ports'
/// certificates and signing requests, read now: its Object_List, then each
/// Network Port's [`ScPortFiles::PROPERTIES`]. A Network Port of another
/// standard network type names none.
///
/// A part that can't be read doesn't stop the read, so that a File another
/// port names is known to be: the ports in what there is of the list are
/// read, each whatever became of the one before. Only a device silent for
/// two of them is asked for no more.
///
/// # Errors
///
/// Why they couldn't all be learned, and those that were. An Object_List
/// that didn't decode whole, or holds no Device object, which every
/// device's does (Clause 12.11), says nothing of the ports it leaves out.
pub async fn read<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    rate: &RequestLimits,
    address: &DeviceAddress,
    device: Option<u32>,
) -> Result<Vec<ObjectIdentifier>, Unlearned> {
    // Nothing sets it: a caller stops the read by dropping it.
    let cancel = AtomicBool::new(false);
    let mut reader = Reader {
        client,
        device: address.clone(),
        instance: device,
        rate,
        cancel: &cancel,
        rpm: true,
    };
    let list = (reader.object_list(|_, _| {}).await).map_err(halted)?;
    let of_type = |wanted| {
        let objects = list.objects.iter().copied();
        objects.filter(move |object| object.object_type() == wanted)
    };
    let mut why = if list.stopped.is_some() {
        Some(PARTIAL_LIST)
    } else if !list.decoded || of_type(ObjectType::DEVICE).next().is_none() {
        Some(ODD_LIST)
    } else {
        None
    };
    let (mut named, mut silent) = (Vec::new(), false);
    for port in of_type(ObjectType::NETWORK_PORT) {
        let wanted = Wanted::List(&ScPortFiles::PROPERTIES);
        let unread = match reader.properties_or_each(port, wanted).await {
            Ok((rows, _)) => {
                let (files, unread) = port_files(address, port, &rows);
                named.extend(files);
                unread
            }
            Err(halt) => Some(halted(halt)),
        };
        why = why.or(unread);
        if unread == Some(SILENT) && std::mem::replace(&mut silent, true) {
            break;
        }
    }
    match why {
        None => Ok(named),
        Some(why) => Err(Unlearned { why, named }),
    }
}

/// The Files `port`'s `rows` name, and why they may not be all it names,
/// when they may not.
fn port_files(
    address: &DeviceAddress,
    port: ObjectIdentifier,
    rows: &[RawRow],
) -> (Vec<ObjectIdentifier>, Option<&'static str>) {
    // An aborted signing request's row wins over what the device's Error
    // for another row says, as an aborted row does in `from_rows`.
    let unread = signing_request_unread(rows);
    let why = match ScPortFiles::from_rows(address.clone(), port, rows) {
        Ok(_) => unread,
        // BACnetNetworkType keeps 0 to 63 for the standard (Clause
        // 12.56): a vendor's type may be a BACnet/SC port's, as a
        // device before revision 24 reports one.
        Err(OpsError::ScPort(ScPortFault::NotScPort {
            network_type: Some(kind),
            ..
        })) if kind.to_raw() < 64 => return (Vec::new(), None),
        Err(OpsError::ScPort(ScPortFault::NotScPort { .. })) => Some(VENDOR_TYPE),
        Err(OpsError::ScPort(ScPortFault::NoCertificateFiles { .. })) => unread.or(Some(UNNAMED)),
        // An Abort that ended a row is never the device's answer.
        Err(OpsError::Refused {
            error: error @ RemoteError::Abort { .. },
            ..
        }) => Some(unlearned(&Error::Remote(error))),
        Err(OpsError::Refused { .. }) => unread.or(Some(REFUSED)),
        Err(_) => Some(UNDECODED),
    };
    let references = [
        PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE,
        PropertyIdentifier::ISSUER_CERTIFICATE_FILES,
        PropertyIdentifier::CERTIFICATE_SIGNING_REQUEST_FILE,
    ];
    let files = references
        .into_iter()
        .filter_map(|property| decode_all(row(rows, property)?.as_ref().ok()?))
        .flatten()
        .filter_map(|value| match value {
            PropertyValue::ObjectIdentifier(file) if file.object_type() == ObjectType::FILE => {
                Some(file)
            }
            _ => None,
        });
    (files.collect(), why)
}

/// What the device answered for `property`, if it did.
fn row(rows: &[RawRow], property: PropertyIdentifier) -> Option<&Result<Bytes, PropertyError>> {
    let row = rows.iter().find(|(read, _)| *read == property);
    row.map(|(_, value)| value)
}

/// Why a port's `rows` leave its signing request's File unknown, when they
/// do. Only a File's identifier says which it is (Addendum 135-2020cc,
/// Clause 12.56.Y26), and only the device's UNKNOWN_PROPERTY says the port
/// has none: any other Error, an Abort, a value that doesn't decode,
/// another object or no answer says neither.
/// [`ScPortFiles::from_rows`] reads each as naming none, which is right for
/// `sc-cert`, which never writes it.
fn signing_request_unread(rows: &[RawRow]) -> Option<&'static str> {
    match row(rows, PropertyIdentifier::CERTIFICATE_SIGNING_REQUEST_FILE) {
        Some(Ok(value)) => match decode_all(value).as_deref() {
            Some([PropertyValue::ObjectIdentifier(file)])
                if file.object_type() == ObjectType::FILE =>
            {
                None
            }
            _ => Some(ODD_REQUEST),
        },
        Some(Err(PropertyError::Remote(RemoteError::Error { code, .. })))
            if *code == ErrorCode::UNKNOWN_PROPERTY =>
        {
            None
        }
        Some(Err(PropertyError::Remote(error))) => Some(unlearned(&Error::Remote(*error))),
        _ => Some(ODD_REQUEST),
    }
}

/// Why a read that halted couldn't learn the Files.
fn halted(halt: Halt) -> &'static str {
    match halt {
        Halt::Device(error) => unlearned(&error),
        // The reader's flag is never set.
        Halt::Cancelled => UNSENT,
    }
}

/// Why a read that failed with `error` couldn't learn the Files. A
/// timeout, also a transaction's that gave up (an Abort the client
/// builds), is the device's silence; any other Abort is never its answer.
pub(crate) fn unlearned(error: &Error) -> &'static str {
    let too_long = [
        AbortReason::SEGMENTATION_NOT_SUPPORTED,
        AbortReason::BUFFER_OVERFLOW,
        AbortReason::APDU_TOO_LONG,
    ];
    if timed_out(error) || unreachable(error) {
        return SILENT;
    }
    match error {
        Error::Remote(RemoteError::Abort { reason }) if too_long.contains(reason) => TOO_LONG,
        Error::Remote(RemoteError::Abort { .. }) => ABORTED,
        Error::Remote(RemoteError::Error { .. } | RemoteError::Reject { .. }) => REFUSED,
        Error::Segmentation(_) | Error::SendTooLong { .. } | Error::RoutedPathTooLong { .. } => {
            TOO_LONG
        }
        _ if failed_locally(error) => UNSENT,
        _ => FAILED,
    }
}

/// The most devices a session keeps: past it, a device not yet known is
/// read for each write, and none known is let go.
const MAX_DEVICES: usize = 1024;

/// A device as the ledger tells devices apart: its instance at its
/// address, in its local form.
type Key = (u32, DeviceAddress);

/// What a session knows of one device.
#[derive(Debug)]
struct Named {
    /// The Files it names, with those it named before the tool changed it.
    files: Arc<[ObjectIdentifier]>,
    /// Read since the tool last changed it: no need to read it again.
    fresh: bool,
}

/// What a session knows of the devices it has read.
#[derive(Debug, Default)]
struct Known {
    devices: HashMap<Key, Named>,
    /// Raised by each [`CertFiles::forget`]: a read that started before
    /// one isn't kept, as it may have read the device before the change.
    generation: u64,
}

/// A session's memory of which Files each device's BACnet/SC ports name
/// ([`read`]), so that one read serves every write to the device: kept
/// per device instance and address for the session's life, and read again
/// for a device the tool changes ([`forget`](Self::forget)), the Files it
/// named before kept beside the new. A read out across a forget is kept
/// stale beside them. A read that fails isn't kept, so the next write
/// reads again.
#[derive(Debug, Default)]
pub struct CertFiles {
    known: Mutex<Known>,
}

impl CertFiles {
    /// Nothing known yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The Files the device `device` at `address` names: as known, or read
    /// now and kept.
    ///
    /// # Errors
    ///
    /// Why they couldn't all be learned, and those that were ([`read`]).
    pub async fn named<T: TransportPort + 'static>(
        &self,
        client: &BACnetClient<T>,
        rate: &RequestLimits,
        address: &DeviceAddress,
        device: u32,
    ) -> Result<Arc<[ObjectIdentifier]>, Unlearned> {
        let key = (device, address.clone().localized(client.network_number()));
        self.or_read(key, read(client, rate, address, Some(device)))
            .await
    }

    /// The Files known for `key`, or `read`'s, with those `key` named
    /// before a forget and any kept for it while the read ran. A forget
    /// while it ran leaves them kept stale, so the next write reads again
    /// and keeps them too: the read may have seen the references before the
    /// change. No lock is held across the read.
    pub(crate) async fn or_read(
        &self,
        key: Key,
        read: impl Future<Output = Result<Vec<ObjectIdentifier>, Unlearned>>,
    ) -> Result<Arc<[ObjectIdentifier]>, Unlearned> {
        let generation = {
            let known = self.known.locked();
            match known.devices.get(&key) {
                Some(named) if named.fresh => return Ok(Arc::clone(&named.files)),
                _ => known.generation,
            }
        };
        let mut files = read.await?;
        let mut known = self.known.locked();
        // What was known for `key` stays: what it named before a forget,
        // and what another read kept for it while this one ran. Nothing
        // takes an entry out, so that holds all of it.
        if let Some(named) = known.devices.get(&key) {
            for file in named.files.iter() {
                if !files.contains(file) {
                    files.push(*file);
                }
            }
        }
        let files: Arc<[ObjectIdentifier]> = files.into();
        let fresh = known.generation == generation;
        if known.devices.len() < MAX_DEVICES || known.devices.contains_key(&key) {
            let kept = Arc::clone(&files);
            known.devices.insert(key, Named { files: kept, fresh });
        }
        Ok(files)
    }

    /// Read device `device` again, at every address, before its next File
    /// write: the tool has written its port references, or reinitialized
    /// it. The Files it named stay for a person only.
    pub fn forget(&self, device: u32) {
        let mut known = self.known.locked();
        known.generation = known.generation.wrapping_add(1);
        for ((instance, _), named) in &mut known.devices {
            if *instance == device {
                named.fresh = false;
            }
        }
    }
}

#[cfg(test)]
#[path = "certs_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "certs_read_tests.rs"]
mod read_tests;
