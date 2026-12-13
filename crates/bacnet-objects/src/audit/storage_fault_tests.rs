//! What a reader sees while storage fails an Audit Log (#2921 part B,
//! item 3): Reliability is UNRELIABLE_OTHER, and Status_Flags' FAULT
//! follows it, until the cause clears.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bacnet_types::enums::{PropertyIdentifier, Reliability};
use bacnet_types::primitives::PropertyValue;

use super::AuditLogObject;
use super::held_tests::refusing;
use crate::log_persistence::MemoryLogFiles;
use crate::traits::{BACnetObject, Timed};

/// Reliability and whether Status_Flags' FAULT is set.
pub(super) fn fault(log: &AuditLogObject) -> (Reliability, bool) {
    let PropertyValue::Enumerated(reliability) = log
        .read_property(PropertyIdentifier::RELIABILITY, None)
        .unwrap()
    else {
        panic!("Reliability is an enumeration");
    };
    let PropertyValue::BitString { data, .. } = log
        .read_property(PropertyIdentifier::STATUS_FLAGS, None)
        .unwrap()
    else {
        panic!("Status_Flags is a bit string");
    };
    (Reliability::from_raw(reliability), data[0] & 0x40 != 0)
}

/// Storage failed: UNRELIABLE_OTHER with FAULT set while the log refuses
/// records, both cleared once the image from memory lands.
#[test]
fn a_failed_storage_is_a_fault_until_its_image_lands() {
    let files = MemoryLogFiles::new();
    let (mut log, images, _) = refusing(&files);
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
    // An image that fails keeps the fault.
    log.advance_monotonic_time(Duration::from_secs(100));
    log.wait_for_commits();
    assert_eq!(fault(&log), (Reliability::UNRELIABLE_OTHER, true));
    images.fail.store(false, Ordering::SeqCst);
    for second in [200, 300, 400] {
        log.advance_monotonic_time(Duration::from_secs(second));
        log.wait_for_commits();
    }
    assert!(!log.store.refusing());
    assert_eq!(fault(&log), (Reliability::NO_FAULT_DETECTED, false));
}
