//! `retire_refused` ends an object as `remove` does, through the same code
//! (#2882): an Event Enrollment's failed reset is recorded either way, and
//! Database_Revision, which the refusal moved, doesn't move again. The
//! Load Control's half is in `load_control`'s restart tests, beside its
//! storage.

use super::*;
use crate::database::test_wrapper::NewerRow;
use crate::event_enrollment::EventEnrollmentObject;
use bacnet_types::enums::{EventType, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use bacnet_types::protocol_revision::ProtocolRevision;

fn ee1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::EVENT_ENROLLMENT, 1).unwrap()
}

/// EE-1 with Event_Detection_Enable `detection`: a reset of its evaluator
/// state fails while it is FALSE.
fn enrollment(detection: bool) -> Box<dyn BACnetObject> {
    let mut enrollment = EventEnrollmentObject::new(1, "EE-1", EventType::CHANGE_OF_VALUE).unwrap();
    enrollment
        .write_property(
            PropertyIdentifier::EVENT_DETECTION_ENABLE,
            None,
            PropertyValue::Boolean(detection),
            None,
        )
        .unwrap();
    Box::new(enrollment)
}

/// A database claiming 22 holding EE-1, its reset record set to `record`.
fn database(detection: bool, record: bool) -> ObjectDatabase {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R22);
    db.add(enrollment(detection)).unwrap();
    db.set_enrollment_eval_state_invalidated(ee1(), record);
    db
}

/// With detection disabled the reset fails and is recorded, so the
/// enrollment added back is reset before it evaluates; with it enabled the
/// reset succeeds and clears a record. Removed or refused and retired, the
/// record ends the same, and the take-out moved Database_Revision once.
/// An Event Enrollment lends its evaluator only with `event-reporting`.
#[cfg(feature = "event-reporting")]
#[test]
fn a_retired_enrollment_records_its_reset_as_a_removed_one_does() {
    for detection in [false, true] {
        // Start from the other record, so either way it has to move.
        let mut removed = database(detection, detection);
        removed.remove(&ee1()).unwrap().expect("EE-1 is in");

        let mut db = database(detection, detection);
        let before = db.database_revision();
        let refused = db.with_object_adapter(&ee1(), NewerRow::wrap).unwrap_err();
        let moved = db.database_revision();
        assert_ne!(moved, before);
        // Quiet: the record is as it was until the caller retires it.
        assert_eq!(db.enrollment_eval_state_invalidated(&ee1()), detection);
        let (error, retired) = db.retire_refused(refused);
        assert!(matches!(error, Error::Revision(_)), "{error:?}");
        assert!(retired.is_some());
        assert_eq!(db.database_revision(), moved, "moved once, by the take-out");

        let failed = !detection;
        assert_eq!(removed.enrollment_eval_state_invalidated(&ee1()), failed);
        assert_eq!(
            db.enrollment_eval_state_invalidated(&ee1()),
            failed,
            "detection {detection}"
        );
    }
}

/// Another enrollment added under the identifier since the refusal keeps
/// its own record: retiring the refused one, whose reset fails, leaves it.
#[test]
fn a_new_object_under_the_identifier_keeps_its_record() {
    let mut db = database(false, false);
    let refused = db.with_object_adapter(&ee1(), NewerRow::wrap).unwrap_err();
    db.add(enrollment(true)).unwrap();
    let revision = db.database_revision();
    let (_, retired) = db.retire_refused(refused);
    let original = NewerRow::unwrap(retired.expect("the wrapper"));
    assert_eq!(original.object_identifier(), ee1());
    assert!(!db.enrollment_eval_state_invalidated(&ee1()));
    assert_eq!(db.database_revision(), revision);
}

/// What `AdapterRefused`'s documentation warns of: it is a
/// `core::error::Error` and `Send + Sync`, so a bare `?` into a boxed error
/// compiles, and the refused object goes with the error, unretired.
#[test]
fn a_bare_question_mark_into_a_boxed_error_takes_the_object_away() {
    fn adapt(db: &mut ObjectDatabase) -> Result<(), Box<dyn core::error::Error + Send + Sync>> {
        db.with_object_adapter(&ee1(), NewerRow::wrap)?;
        Ok(())
    }
    let mut db = database(false, false);
    let error = adapt(&mut db).unwrap_err();
    let refused = error.downcast_ref::<AdapterRefused>().expect("the refusal");
    assert!(refused.object.is_some());
    assert!(db.get(&ee1()).is_none());
    // Never retired, so its failed reset was never recorded.
    assert!(!db.enrollment_eval_state_invalidated(&ee1()));
}
