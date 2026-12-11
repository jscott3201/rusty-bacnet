//! Reading the fixed parts of a journal: its header, its mark and the
//! frame of one transaction. Nothing here trusts a length before the
//! checksum over it has passed.

use bacnet_types::primitives::ObjectIdentifier;

use super::replay::MarkState;
use super::{
    HEADER_LEN, MAGIC, MARK_LEN, MARK_OFFSET, MAX_BODY_LEN, Mark, PersistenceError,
    TRANSACTION_HEADER_LEN, TRANSACTION_TRAILER_LEN, VERSION, WHAT, header,
};
use crate::durable::crc32;
use crate::snapshot::PersistenceErrorKind;

/// Whether every octet of `octets` is `value`; true of none.
pub(super) fn is_all(octets: &[u8], value: u8) -> bool {
    octets.iter().all(|octet| *octet == value)
}

fn be32(octets: &[u8]) -> Option<(u32, &[u8])> {
    let (field, rest) = octets.split_first_chunk::<4>()?;
    Some((u32::from_be_bytes(*field), rest))
}

fn be64(octets: &[u8]) -> Option<(u64, &[u8])> {
    let (field, rest) = octets.split_first_chunk::<8>()?;
    Some((u64::from_be_bytes(*field), rest))
}

/// What the first octets of a journal are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HeadRead {
    /// This object's header.
    Written,
    /// No journal yet: nothing, erased flash (all 0xFF), space never
    /// filled (all zero), or the start of this object's header and no
    /// more, which a creation cut short leaves.
    Blank,
    /// Anything else: octets that are not a header, or one whose checksum
    /// fails.
    Bad,
}

/// Read the header of `journal`, kept for `object`.
///
/// A header whose checksum passes and that names another version or
/// another object is sound, and not this log's to replay: that is the
/// error. Its fields are believed only because the checksum over them
/// passed.
pub(super) fn read_head(
    journal: &[u8],
    object: ObjectIdentifier,
) -> Result<HeadRead, PersistenceError> {
    if is_all(journal, 0xff) || is_all(journal, 0) {
        return Ok(HeadRead::Blank);
    }
    let expected = header(object);
    let Some(head) = journal.first_chunk::<HEADER_LEN>() else {
        return Ok(if expected.starts_with(journal) {
            HeadRead::Blank
        } else {
            HeadRead::Bad
        });
    };
    if *head == expected {
        return Ok(HeadRead::Written);
    }
    let Some((tag, rest)) = head.split_first_chunk::<8>() else {
        return Ok(HeadRead::Bad);
    };
    let Some((version, rest)) = rest.split_first_chunk::<2>() else {
        return Ok(HeadRead::Bad);
    };
    let Some((_object, rest)) = rest.split_first_chunk::<4>() else {
        return Ok(HeadRead::Bad);
    };
    let Some((stored, _)) = be32(rest) else {
        return Ok(HeadRead::Bad);
    };
    let covered = head.len().saturating_sub(4);
    if *tag != MAGIC || crc32(head.get(..covered).unwrap_or_default()) != stored {
        return Ok(HeadRead::Bad);
    }
    let version = u16::from_be_bytes(*version);
    if version != VERSION {
        return Err(
            PersistenceError::new(PersistenceErrorKind::UnknownVersion(version), "")
                .in_format(WHAT),
        );
    }
    // Sound, this version, and not the header this object writes.
    Err(PersistenceError::new(
        PersistenceErrorKind::OtherObject,
        "belongs to another object",
    )
    .in_format(WHAT))
}

/// Read the checkpoint mark of `journal`. A journal that ends inside its
/// mark has a zero mark if what is there is zero.
pub(super) fn read_mark(journal: &[u8]) -> MarkState {
    let Some(rest) = journal.get(MARK_OFFSET..) else {
        return MarkState::Zero;
    };
    let Some(mark) = rest.first_chunk::<MARK_LEN>() else {
        return if is_all(rest, 0) {
            MarkState::Zero
        } else {
            MarkState::Bad
        };
    };
    // The last four octets are padding, outside the checksum, and not
    // read.
    let Some((checked, _padding)) = mark.split_first_chunk::<20>() else {
        return MarkState::Bad;
    };
    if is_all(checked, 0) {
        return MarkState::Zero;
    }
    let fields = checked.get(..16).unwrap_or_default();
    let read = be64(checked).and_then(|(generation, rest)| {
        let (total_record_count, rest) = be64(rest)?;
        let (stored, _) = be32(rest)?;
        Some((generation, total_record_count, stored))
    });
    match read {
        Some((generation, total_record_count, stored))
            if generation != 0 && crc32(fields) == stored =>
        {
            MarkState::At(Mark {
                generation,
                total_record_count,
            })
        }
        _ => MarkState::Bad,
    }
}

/// What the octets at the start of `rest` are, read as a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Framed<'a> {
    /// A transaction whose two checksums pass.
    Whole {
        number: u64,
        body: &'a [u8],
        /// Its octets, header and trailer included.
        length: usize,
    },
    /// Fewer octets than a header, or a header whose checksum fails.
    NoHeader,
    /// A header whose checksum passes, naming an empty body or one past
    /// the transaction cap: nothing a writer writes.
    BadLength,
    /// A header whose checksum passes, naming more octets than follow it.
    Short,
    /// A header whose checksum passes and a body whose checksum fails.
    BadBody {
        /// The octets the header says the transaction takes.
        length: usize,
        /// The body's octets, which nothing vouches for.
        body: &'a [u8],
    },
}

/// Read the transaction at the start of `rest`.
pub(super) fn read_transaction(rest: &[u8]) -> Framed<'_> {
    let Some((header, after)) = rest.split_first_chunk::<TRANSACTION_HEADER_LEN>() else {
        return Framed::NoHeader;
    };
    let Some((fields, stored)) = header.split_first_chunk::<12>() else {
        return Framed::NoHeader;
    };
    let read = be32(fields).and_then(|(body_length, rest)| {
        let (number, _) = be64(rest)?;
        let (stored, _) = be32(stored)?;
        Some((body_length, number, stored))
    });
    let Some((body_length, number, stored)) = read else {
        return Framed::NoHeader;
    };
    if crc32(fields) != stored {
        return Framed::NoHeader;
    }
    // The header's checksum passed: its length is what a writer wrote.
    let body_length = match usize::try_from(body_length) {
        Ok(length) if length != 0 && length <= MAX_BODY_LEN => length,
        _ => return Framed::BadLength,
    };
    let Some((body, trailer)) = after.split_at_checked(body_length) else {
        return Framed::Short;
    };
    let Some((trailer, _)) = be32(trailer) else {
        return Framed::Short;
    };
    // Under the transaction cap, so neither sum can overflow.
    let covered = TRANSACTION_HEADER_LEN.saturating_add(body_length);
    let length = covered.saturating_add(TRANSACTION_TRAILER_LEN);
    if crc32(rest.get(..covered).unwrap_or_default()) != trailer {
        return Framed::BadBody { length, body };
    }
    Framed::Whole {
        number,
        body,
        length,
    }
}
