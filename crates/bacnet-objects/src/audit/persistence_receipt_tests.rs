use bacnet_types::bitstring::LogStatus;
use bacnet_types::constructed::{
    BACnetAuditLogDatum, BACnetAuditLogRecord, BACnetAuditLogRecordResult,
};
use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};

use super::persistence::encode_snapshot_v1;
use super::test_support::{storage, stored};
use super::{
    AuditLogSnapshot, CompletedAuditReceipt, MAX_AUDIT_RECEIPT_KEY_BYTES,
    MAX_COMPLETED_AUDIT_RECEIPTS,
};
use crate::log_persistence::{LockPolicy, MemoryLogFiles};
use crate::snapshot::audit_log;

#[test]
fn forwarding_v1_reopen_reapplies_member_of_and_keeps_the_old_slot() {
    use crate::traits::BACnetObject;

    let files = MemoryLogFiles::new();
    let expected = snapshot_with_record();
    let bytes = encode_snapshot_v1(&expected).unwrap();
    files.set_slot(1, Some(bytes.clone()));
    let mut log =
        super::AuditLogObject::new(1, "v1", 1, storage(&files), LockPolicy::Require).unwrap();
    assert!(log.audit_log().and_then(|log| log.forwarding()).is_none());
    let parent = bacnet_types::constructed::BACnetDeviceObjectReference {
        device_identifier: Some(ObjectIdentifier::new(ObjectType::DEVICE, 20).unwrap()),
        object_identifier: ObjectIdentifier::new(ObjectType::AUDIT_LOG, 7).unwrap(),
    };
    log.set_member_of(Some(parent.clone()));
    assert_eq!(
        log.audit_log()
            .and_then(|log| log.forwarding())
            .unwrap()
            .parent(),
        &parent
    );
    // The open wrote the state again, one generation on, as version 5 in
    // the other slot; the old slot is left as it was.
    let upgraded = AuditLogSnapshot {
        generation: expected.generation + 1,
        ..expected
    };
    assert_eq!(log.current_snapshot(), upgraded);
    assert!(log.current_snapshot().completed_receipts.is_empty());
    assert_eq!(stored(&files, oid()).unwrap().unwrap(), upgraded);
    assert_eq!(files.slot(1), Some(bytes));
    assert_eq!(&files.slot(0).unwrap()[8..10], &5u16.to_be_bytes());
}

fn oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::AUDIT_LOG, 1).unwrap()
}

fn snapshot(receipts: Vec<CompletedAuditReceipt>) -> AuditLogSnapshot {
    AuditLogSnapshot {
        object_identifier: oid(),
        generation: 1,
        capacity: 1,
        log_enable: true,
        total_record_count: 0,
        records: Vec::new(),
        completed_receipts: receipts,
        description: None,
    }
}

fn snapshot_with_record() -> AuditLogSnapshot {
    let mut snapshot = snapshot(Vec::new());
    snapshot.total_record_count = 1;
    snapshot.records.push(BACnetAuditLogRecordResult {
        sequence_number: 1,
        record: BACnetAuditLogRecord {
            timestamp: (
                Date {
                    year: 124,
                    month: 2,
                    day: 29,
                    day_of_week: 4,
                },
                Time {
                    hour: 12,
                    minute: 0,
                    second: 0,
                    hundredths: 0,
                },
            ),
            datum: BACnetAuditLogDatum::LogStatus(LogStatus::empty()),
        },
    });
    snapshot
}

fn rewrite_checksum(data: &mut [u8]) {
    let checksum_start = data.len() - 4;
    let mut crc = !0u32;
    for byte in &data[..checksum_start] {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    data[checksum_start..].copy_from_slice(&(!crc).to_be_bytes());
}

#[test]
fn schema_v1_loads_with_empty_receipts_and_v2_round_trips_them() {
    let v1 = snapshot_with_record();
    let decoded = audit_log::decode(oid(), &encode_snapshot_v1(&v1).unwrap()).unwrap();
    assert_eq!(decoded, v1);

    let receipt = CompletedAuditReceipt::new(b"exact-request".to_vec(), 1_725_000_000_123).unwrap();
    let v2 = snapshot(vec![receipt]);
    let decoded = audit_log::decode(oid(), &audit_log::encode(&v2).unwrap()).unwrap();
    assert_eq!(decoded, v2);
}

#[test]
fn unknown_and_malformed_v2_receipt_fields_fail_closed() {
    const RECEIPT_COUNT_OFFSET: usize = 26 + 4 + 1 + 8 + 4;
    const RECEIPT_KEY_LENGTH_OFFSET: usize = RECEIPT_COUNT_OFFSET + 4 + 8;

    let valid = snapshot(vec![CompletedAuditReceipt::new(vec![1], 100).unwrap()]);
    let original = audit_log::encode(&valid).unwrap();
    // Each patched slot is refused by a start, which leaves it as found.
    let refused = |image: Vec<u8>| {
        let files = MemoryLogFiles::new();
        files.set_slot(1, Some(image.clone()));
        assert!(
            super::AuditLogObject::new(1, "AL-1", 2, storage(&files), LockPolicy::Require).is_err()
        );
        assert_eq!(files.slot(1), Some(image));
        // Opening makes a missing slot, with nothing in it.
        assert!(files.slot(0).unwrap_or_default().is_empty());
        true
    };

    let mut unknown = original.clone();
    unknown[8..10].copy_from_slice(&6u16.to_be_bytes());
    rewrite_checksum(&mut unknown);
    assert!(refused(unknown));

    let mut count_overflow = original.clone();
    count_overflow[RECEIPT_COUNT_OFFSET..RECEIPT_COUNT_OFFSET + 4]
        .copy_from_slice(&((MAX_COMPLETED_AUDIT_RECEIPTS + 1) as u32).to_be_bytes());
    rewrite_checksum(&mut count_overflow);
    assert!(refused(count_overflow));

    let mut key_overflow = original.clone();
    key_overflow[RECEIPT_KEY_LENGTH_OFFSET..RECEIPT_KEY_LENGTH_OFFSET + 4]
        .copy_from_slice(&((MAX_AUDIT_RECEIPT_KEY_BYTES + 1) as u32).to_be_bytes());
    rewrite_checksum(&mut key_overflow);
    assert!(refused(key_overflow));

    let mut truncated_key = original;
    truncated_key[RECEIPT_KEY_LENGTH_OFFSET..RECEIPT_KEY_LENGTH_OFFSET + 4]
        .copy_from_slice(&2u32.to_be_bytes());
    rewrite_checksum(&mut truncated_key);
    assert!(refused(truncated_key));
}
