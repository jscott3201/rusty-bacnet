//! A Load Control the adapter hook refuses (#2882): taken out quietly, its
//! request runs on and its application hears nothing; retired by the
//! caller, it ends as a removed one does, the application told to stop and
//! the request saved as ended, with Database_Revision moved once.

use super::*;
use crate::database::test_wrapper::NewerRow;
use crate::traits::ObjectStorageAccess;
use bacnet_types::protocol_revision::ProtocolRevision;

#[test]
fn a_retired_load_control_ends_its_request_as_a_removed_one_does() {
    let (store, clock) = (Arc::new(Store::default()), test_clock());
    let app = TestShedder::new(ShedProgress::Compliant, 2, 2);
    let mut lc = kept(&store, &clock, &app);
    write_start(&mut lc, at(0));
    assert_eq!(present_value(&lc), COMPLIANT);
    lc.wait_for_saves();
    assert_eq!(store.held().state, COMPLIANT);
    app.take();
    let oid = lc.object_identifier();
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R22);
    db.set_clock_reader(Some(clock.clone() as Arc<dyn ClockReader>));
    db.add(Box::new(lc)).unwrap();

    let before = db.database_revision();
    let refused = db.with_object_adapter(&oid, NewerRow::wrap).unwrap_err();
    let moved = db.database_revision();
    assert_ne!(moved, before);
    assert!(app.take().is_empty(), "the quiet take-out tells nothing");

    let (error, retired) = db.retire_refused(refused);
    assert!(matches!(error, Error::Revision(_)), "{error:?}");
    assert_eq!(app.take(), [Told::Stop]);
    assert_eq!(db.database_revision(), moved, "moved once, by the take-out");
    let mut original = NewerRow::unwrap(retired.expect("the wrapper"));
    let lc: &mut LoadControlObject = original
        .as_stored_any_mut(ObjectStorageAccess(()))
        .downcast_mut()
        .expect("LC-1");
    assert_eq!(present_value(lc), INACTIVE);
    lc.wait_for_saves();
    assert_eq!(store.held().state, INACTIVE);
}
