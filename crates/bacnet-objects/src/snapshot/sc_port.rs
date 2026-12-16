//! A BACnet/SC port's activated certificates and direct-connect settings
//! (`RBNSCP01`, #2852), as `FileScPortPersistence` (with std) writes its
//! file.
//!
//! After the magic tag and the four-octet identifier of the Network Port
//! object:
//!
//! - one octet of flags: bit 0 set when the port initiates direct
//!   connections, bit 1 when it accepts them, bit 2 when an activation put
//!   the certificates there and clear when the configuration did, bit 3 the
//!   same for the two direct-connect settings ([`ScPortOrigin`]), the other
//!   bits zero;
//! - the operational certificate, then the first and the second issuer
//!   certificate, each as its length in four big-endian octets and then
//!   that many octets of PEM, at most
//!   [`MAX_CERTIFICATE_PEM_OCTETS`]; an issuer slot that is empty has
//!   length zero;
//! - the CRC-32 (IEEE 802.3) of every octet before it, big-endian.
//!
//! The format holds public material only. It has no field for a private
//! key, a signing request or a value that waits for activation, and the
//! codec reads none: what each PEM holds is for the TLS library to decode,
//! before anything uses it.

use crate::prelude::*;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::sc_port::MAX_CERTIFICATE_PEM_OCTETS;

use super::PersistenceError;
use super::framing;
use crate::network_port::{ScPortOrigin, ScPortSnapshot};

/// The format's tag, version 1.
pub const MAGIC: [u8; 8] = *b"RBNSCP01";
/// The most octets a file may take: the header, the flags, three
/// certificates of the largest size with their lengths, and the checksum.
pub const MAX_LEN: usize = framing::HEADER_LEN + 1 + 3 * (4 + MAX_CERTIFICATE_PEM_OCTETS) + 4;

/// The flag of a port that initiates direct connections.
const DIRECT_INITIATE: u8 = 0b01;
/// The flag of a port that accepts direct connections.
const DIRECT_ACCEPT: u8 = 0b10;
/// The flag of certificates an activation put there.
const CERTIFICATES_CHANGED: u8 = 0b100;
/// The flag of direct-connect settings an activation put there.
const SETTINGS_CHANGED: u8 = 0b1000;

/// The file octets for `snapshot`, saved for the Network Port `port`.
///
/// Refuses
/// ([`RefusedOnEncode`](super::PersistenceErrorKind::RefusedOnEncode)) a
/// certificate past [`MAX_CERTIFICATE_PEM_OCTETS`]: what [`decode`] would
/// refuse.
pub fn encode(
    port: ObjectIdentifier,
    snapshot: &ScPortSnapshot,
) -> Result<Vec<u8>, PersistenceError> {
    encode_file(port, snapshot).map_err(|error| error.in_format("BACnet/SC port snapshot"))
}

/// The snapshot a file's `octets` hold for the Network Port `port`.
///
/// Refuses octets past [`MAX_LEN`], without the format's tag (a later
/// version of it is
/// [`UnknownVersion`](super::PersistenceErrorKind::UnknownVersion)), saved
/// for another object, with a checksum that doesn't match, with flags no
/// save writes, with a certificate past [`MAX_CERTIFICATE_PEM_OCTETS`] or
/// cut short, or with octets after the last certificate.
pub fn decode(port: ObjectIdentifier, octets: &[u8]) -> Result<ScPortSnapshot, PersistenceError> {
    decode_file(port, octets).map_err(|error| error.in_format("BACnet/SC port file"))
}

fn encode_file(
    port: ObjectIdentifier,
    snapshot: &ScPortSnapshot,
) -> Result<Vec<u8>, PersistenceError> {
    let certificates = certificates(snapshot);
    if (certificates.iter()).any(|pem| pem.len() > MAX_CERTIFICATE_PEM_OCTETS) {
        return Err(crate::snapshot::refused_on_encode(
            "holds a certificate too large to save",
        ));
    }
    let mut body =
        Vec::with_capacity(1 + certificates.iter().map(|pem| 4 + pem.len()).sum::<usize>());
    let flags = [
        (snapshot.direct_initiate, DIRECT_INITIATE),
        (snapshot.direct_accept, DIRECT_ACCEPT),
        (
            snapshot.certificates_origin == ScPortOrigin::Changed,
            CERTIFICATES_CHANGED,
        ),
        (
            snapshot.settings_origin == ScPortOrigin::Changed,
            SETTINGS_CHANGED,
        ),
    ];
    body.push(
        flags
            .iter()
            .filter(|(set, _)| *set)
            .fold(0, |all, (_, flag)| all | flag),
    );
    for pem in certificates {
        // Within the cap, so the length fits.
        body.extend_from_slice(&(pem.len() as u32).to_be_bytes());
        body.extend_from_slice(pem);
    }
    let mut octets = framing::seal(&MAGIC, port, &body);
    let checksum = crate::durable::crc32(&octets);
    octets.extend_from_slice(&checksum.to_be_bytes());
    Ok(octets)
}

/// The snapshot's three certificates in the order the file keeps them.
fn certificates(snapshot: &ScPortSnapshot) -> [&[u8]; 3] {
    let [first, second] = &snapshot.issuer_certificates;
    [&snapshot.operational_certificate, first, second]
}

fn decode_file(port: ObjectIdentifier, octets: &[u8]) -> Result<ScPortSnapshot, PersistenceError> {
    // The tag, the version and the object come first, so a file of a later
    // version is named as one whatever its checksum covers.
    let body = framing::open(octets, &MAGIC, None, MAX_LEN, port)?.1;
    let Some((body, checksum)) = body.split_last_chunk::<4>() else {
        return Err(crate::snapshot::truncated("ends before its checksum"));
    };
    let covered = &octets[..octets.len() - checksum.len()];
    if crate::durable::crc32(covered) != u32::from_be_bytes(*checksum) {
        return Err(crate::snapshot::damaged(
            "has a checksum that doesn't match",
        ));
    }
    let Some((&flags, mut rest)) = body.split_first() else {
        return Err(crate::snapshot::truncated("ends before its settings"));
    };
    if flags & !(DIRECT_INITIATE | DIRECT_ACCEPT | CERTIFICATES_CHANGED | SETTINGS_CHANGED) != 0 {
        return Err(crate::snapshot::damaged("holds settings no save writes"));
    }
    let mut certificate = || -> Result<Vec<u8>, PersistenceError> {
        let Some((length, after)) = rest.split_first_chunk::<4>() else {
            return Err(crate::snapshot::truncated(
                "ends inside a certificate's length",
            ));
        };
        let length = u32::from_be_bytes(*length) as usize;
        if length > MAX_CERTIFICATE_PEM_OCTETS {
            return Err(crate::snapshot::damaged("holds a certificate too large"));
        }
        let Some((pem, after)) = after.split_at_checked(length) else {
            return Err(crate::snapshot::truncated("ends inside a certificate"));
        };
        rest = after;
        Ok(pem.to_vec())
    };
    let operational_certificate = certificate()?;
    let issuer_certificates = [certificate()?, certificate()?];
    if !rest.is_empty() {
        return Err(crate::snapshot::damaged(
            "holds octets after its last certificate",
        ));
    }
    let origin = |changed: u8| match flags & changed {
        0 => ScPortOrigin::Configured,
        _ => ScPortOrigin::Changed,
    };
    Ok(ScPortSnapshot {
        certificates_origin: origin(CERTIFICATES_CHANGED),
        operational_certificate,
        issuer_certificates,
        settings_origin: origin(SETTINGS_CHANGED),
        direct_initiate: flags & DIRECT_INITIATE != 0,
        direct_accept: flags & DIRECT_ACCEPT != 0,
    })
}

#[cfg(test)]
#[path = "sc_port_tests.rs"]
mod tests;
