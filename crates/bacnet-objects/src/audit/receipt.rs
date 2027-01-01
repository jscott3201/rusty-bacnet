use crate::prelude::*;

use bacnet_types::error::{Error, RangeError};

/// Repository retention policy for completed confirmed Audit receipts.
pub const COMPLETED_AUDIT_RECEIPT_RETENTION_MILLIS: u64 = 60_000;
/// Maximum completed confirmed Audit receipts retained by one Audit Log.
pub const MAX_COMPLETED_AUDIT_RECEIPTS: usize = 256;
/// Maximum exact-key size, including the bounded 64-KiB service payload.
pub const MAX_AUDIT_RECEIPT_KEY_BYTES: usize = 64 * 1024 + 1024;

/// One completed confirmed Audit request retained in an Audit Log snapshot.
///
/// The opaque key is an injective server-owned encoding of the canonical
/// requester and complete confirmed request. Persistence implementations must
/// retain this field with the records from the same snapshot transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedAuditReceipt {
    key: Vec<u8>,
    completed_at_unix_millis: u64,
}

impl CompletedAuditReceipt {
    /// Construct one bounded completed receipt at a Unix UTC millisecond.
    pub fn new(key: Vec<u8>, completed_at_unix_millis: u64) -> Result<Self, Error> {
        validate_key(&key)?;
        Ok(Self {
            key,
            completed_at_unix_millis,
        })
    }

    /// Exact opaque request identity.
    pub fn key(&self) -> &[u8] {
        &self.key
    }

    /// Restart-stable UTC completion time in Unix milliseconds.
    pub fn completed_at_unix_millis(&self) -> u64 {
        self.completed_at_unix_millis
    }
}

/// Result of atomically checking and storing a confirmed Audit receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmedAuditNotificationOutcome {
    /// Notifications and the newly completed receipt were durably accepted.
    Stored,
    /// The exact completed receipt was already retained and no state changed.
    Duplicate,
}

pub(super) fn validate_key(key: &[u8]) -> Result<(), Error> {
    if key.is_empty() {
        return Err(Error::invalid_argument(
            "AuditLog completed receipt key must not be empty",
        ));
    }
    if key.len() > MAX_AUDIT_RECEIPT_KEY_BYTES {
        return Err(
            RangeError::new("AuditLog completed receipt key length {} exceeds {}")
                .with_values(key.len() as u64, MAX_AUDIT_RECEIPT_KEY_BYTES as u64)
                .into(),
        );
    }
    Ok(())
}

pub(crate) fn validate_receipts(receipts: &[CompletedAuditReceipt]) -> Result<(), Error> {
    if receipts.len() > MAX_COMPLETED_AUDIT_RECEIPTS {
        return Err(
            RangeError::new("AuditLog completed receipt count {} exceeds {}")
                .with_values(receipts.len() as u64, MAX_COMPLETED_AUDIT_RECEIPTS as u64)
                .into(),
        );
    }
    let first_repeat = first_repeated_key(receipts);
    for (index, receipt) in receipts.iter().enumerate() {
        validate_key(receipt.key())?;
        if first_repeat == Some(index) {
            return Err(Error::invalid_argument(
                "AuditLog completed receipt keys must be unique",
            ));
        }
    }
    Ok(())
}

/// The index of the first receipt whose key an earlier one already has.
/// Sorting the indices by key, then index, puts each key's receipts side
/// by side in order, so every one after the first of its run repeats a key:
/// no hashing of keys up to 65 KiB long, and one allocation (#2233).
pub(super) fn first_repeated_key(receipts: &[CompletedAuditReceipt]) -> Option<usize> {
    if receipts.len() < 2 {
        return None;
    }
    let mut order: Vec<usize> = (0..receipts.len()).collect();
    order.sort_unstable_by(|&left, &right| {
        receipts[left]
            .key()
            .cmp(receipts[right].key())
            .then(left.cmp(&right))
    });
    order
        .windows(2)
        .filter(|pair| receipts[pair[0]].key() == receipts[pair[1]].key())
        .map(|pair| pair[1])
        .min()
}

pub(super) fn contains(
    receipts: &[CompletedAuditReceipt],
    key: &[u8],
    now_unix_millis: u64,
) -> Result<bool, Error> {
    validate_key(key)?;
    Ok(receipts.iter().any(|receipt| {
        receipt.key() == key
            && now_unix_millis >= receipt.completed_at_unix_millis()
            && now_unix_millis - receipt.completed_at_unix_millis()
                < COMPLETED_AUDIT_RECEIPT_RETENTION_MILLIS
    }))
}

#[cfg(test)]
pub(crate) fn insert(
    receipts: &mut Vec<CompletedAuditReceipt>,
    receipt: CompletedAuditReceipt,
) -> Result<ConfirmedAuditNotificationOutcome, Error> {
    insert_removing(receipts, receipt, &mut Vec::new())
}

/// Store `receipt` in `receipts`, or answer `Duplicate` for a key already
/// held, with every receipt it takes out of the list pushed onto
/// `removed` beside the index it was taken from, in the order taken:
/// those past their retention, then the oldest of a full list. Putting
/// them back last first, each at its index, after taking off the one
/// stored, leaves the list as it was. They are taken out whatever the
/// outcome.
pub(crate) fn insert_removing(
    receipts: &mut Vec<CompletedAuditReceipt>,
    receipt: CompletedAuditReceipt,
    removed: &mut Vec<(usize, CompletedAuditReceipt)>,
) -> Result<ConfirmedAuditNotificationOutcome, Error> {
    validate_key(receipt.key())?;
    let now = receipt.completed_at_unix_millis();
    let mut index = 0;
    while let Some(stored) = receipts.get(index) {
        if now >= stored.completed_at_unix_millis()
            && now - stored.completed_at_unix_millis() < COMPLETED_AUDIT_RECEIPT_RETENTION_MILLIS
        {
            index += 1;
        } else {
            removed.push((index, receipts.remove(index)));
        }
    }
    if receipts.iter().any(|stored| stored.key() == receipt.key()) {
        return Ok(ConfirmedAuditNotificationOutcome::Duplicate);
    }
    if receipts.len() == MAX_COMPLETED_AUDIT_RECEIPTS {
        let oldest = receipts
            .iter()
            .enumerate()
            .min_by_key(|(index, stored)| (stored.completed_at_unix_millis(), *index))
            .map(|(index, _)| index)
            .expect("a full receipt list is nonempty");
        removed.push((oldest, receipts.remove(oldest)));
    }
    receipts.push(receipt);
    Ok(ConfirmedAuditNotificationOutcome::Stored)
}
