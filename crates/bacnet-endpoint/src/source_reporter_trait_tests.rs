//! SourceReporter hands every `BACnetObject` method to the object it wraps
//! (#1097). The rows and the probe are shared with DeviceReadView's tests in
//! bacnet-server, and the trait's methods are read from its source: a method
//! added there fails `every_bacnet_object_method_has_a_forwarding_row` until
//! it has a row, and `every_method_reaches_the_wrapped_object` until
//! SourceReporter forwards it, arguments and answer unchanged.

use super::*;
#[path = "../../bacnet-objects/tests/support/forwarding/mod.rs"]
mod forwarding;

use bacnet_types::enums::ObjectType;
use forwarding::fixtures::oid;
use forwarding::probe::{CallLog, Probe, take};
use forwarding::rows::rows;

/// What one row answered, and the calls the probe logged for it.
type Outcome = (&'static str, String, Vec<String>);

#[test]
fn every_bacnet_object_method_has_a_forwarding_row() {
    forwarding::assert_rows_cover_the_trait();
    forwarding::assert_probe_answers_every_row();
}

/// Run every row on `object`, the probe's log beside each answer.
fn outcomes(object: &mut dyn BACnetObject, log: &CallLog) -> Vec<Outcome> {
    rows()
        .map(|(name, row)| (name, row.call(object), take(log)))
        .collect()
}

#[test]
fn every_method_reaches_the_wrapped_object() {
    let log = CallLog::default();
    let probe = Probe::new(ObjectType::ANALOG_VALUE, log.clone());
    let mut object: Box<dyn BACnetObject> = Box::new(probe);
    let direct = outcomes(object.as_mut(), &log);
    // Installing moves the box, not the probe, so the capabilities it lends
    // keep their addresses.
    let owner = AuditOwnership::for_source(
        oid(ObjectType::DEVICE, 123),
        oid(ObjectType::AUDIT_REPORTER, 1),
    );
    install(
        &mut object,
        &owner,
        bacnet_types::protocol_revision::ProtocolRevision::HIGHEST,
    )
    .unwrap();
    // The install read the probe's rows to judge them against the claim.
    assert_eq!(take(&log), ["object_identifier()", "property_metadata()"]);
    let active = outcomes(object.as_mut(), &log);
    owner.seal();
    let sealed = outcomes(object.as_mut(), &log);
    for ((expected, active), sealed) in direct.iter().zip(&active).zip(&sealed) {
        let name = expected.0;
        for outcome in [active, sealed] {
            assert_eq!(
                outcome, expected,
                "{name}: SourceReporter must forward it, arguments and answer unchanged"
            );
        }
    }
}

/// A wrapped object that advertises Audit_Source_Reporter as writable:
/// while the source is active, the adapter's rows say it isn't.
struct WritableSource;

impl BACnetObject for WritableSource {
    fn object_identifier(&self) -> ObjectIdentifier {
        oid(ObjectType::AUDIT_REPORTER, 1)
    }
    fn object_name(&self) -> &str {
        "writable-source"
    }
    fn read_property(&self, _: PropertyIdentifier, _: Option<u32>) -> Result<PropertyValue, Error> {
        Ok(PropertyValue::Boolean(false))
    }
    fn write_property(
        &mut self,
        _: PropertyIdentifier,
        _: Option<u32>,
        _: PropertyValue,
        _: Option<u8>,
    ) -> Result<(), Error> {
        Ok(())
    }
    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        let source = [PropertyIdentifier::AUDIT_SOURCE_REPORTER];
        crate::test_rows::rows(&source, &source)
    }
}

#[test]
fn an_active_source_rows_keep_audit_source_reporter_read_only() {
    use bacnet_objects::property_metadata::is_writable_property;
    let source = PropertyIdentifier::AUDIT_SOURCE_REPORTER;
    let mut object: Box<dyn BACnetObject> = Box::new(WritableSource);
    assert!(is_writable_property(&*object, source));
    let owner = AuditOwnership::for_source(
        oid(ObjectType::DEVICE, 123),
        oid(ObjectType::AUDIT_REPORTER, 1),
    );
    install(
        &mut object,
        &owner,
        bacnet_types::protocol_revision::ProtocolRevision::HIGHEST,
    )
    .unwrap();
    assert!(!is_writable_property(&*object, source));
    assert!(
        object
            .write_property(source, None, PropertyValue::Boolean(true), None)
            .is_err()
    );
    owner.seal();
    assert!(is_writable_property(&*object, source));
}
