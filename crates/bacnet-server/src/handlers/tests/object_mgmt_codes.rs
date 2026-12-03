//! CreateObject and DeleteObject refusal codes (#2171): a type the Device
//! lists but the server doesn't create against one it doesn't support
//! (Clause 15.3.1.3), the reserved instance 4194303 (Clause 12.1.1), and
//! DeleteObject asking the object itself (Clause 15.4.1.3).

use super::*;
use bacnet_objects::device::{IMPLEMENTED_OBJECT_TYPES, supported_object_types};
use bacnet_objects::property_metadata::PropertyMetadata;
use bacnet_services::object_mgmt::{CreateObjectRequest, DeleteObjectRequest, ObjectSpecifier};
use std::borrow::Cow;

fn create(db: &mut ObjectDatabase, object_specifier: ObjectSpecifier) -> Result<(), Error> {
    let mut request = BytesMut::new();
    CreateObjectRequest {
        object_specifier,
        list_of_initial_values: vec![],
    }
    .encode(&mut request)
    .unwrap();
    let mut response = BytesMut::new();
    let result = handle_create_object(db, &request, &mut response);
    if result.is_err() {
        assert!(response.is_empty());
    }
    result
}

fn delete(db: &mut ObjectDatabase, oid: ObjectIdentifier) -> Result<(), Error> {
    let mut request = BytesMut::new();
    DeleteObjectRequest {
        object_identifier: oid,
    }
    .encode(&mut request);
    handle_delete_object(db, &request).map(|_removed| ())
}

fn refusal(result: Result<(), Error>) -> (ErrorClass, ErrorCode) {
    match result {
        Err(Error::Remote(RemoteError::Error { class, code })) => (class, code),
        other => panic!("expected a protocol refusal, got {other:?}"),
    }
}

fn object(kind: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(kind, instance).unwrap()
}

/// The types the factory builds; the rest of the listed types aren't
/// creatable (#2172).
const CREATABLE: [ObjectType; 27] = [
    ObjectType::ANALOG_INPUT,
    ObjectType::ANALOG_OUTPUT,
    ObjectType::ANALOG_VALUE,
    ObjectType::BINARY_INPUT,
    ObjectType::BINARY_OUTPUT,
    ObjectType::BINARY_VALUE,
    ObjectType::MULTI_STATE_INPUT,
    ObjectType::MULTI_STATE_OUTPUT,
    ObjectType::MULTI_STATE_VALUE,
    ObjectType::INTEGER_VALUE,
    ObjectType::POSITIVE_INTEGER_VALUE,
    ObjectType::LARGE_ANALOG_VALUE,
    ObjectType::CHARACTERSTRING_VALUE,
    ObjectType::OCTETSTRING_VALUE,
    ObjectType::BITSTRING_VALUE,
    ObjectType::DATE_VALUE,
    ObjectType::TIME_VALUE,
    ObjectType::DATETIME_VALUE,
    ObjectType::DATEPATTERN_VALUE,
    ObjectType::TIMEPATTERN_VALUE,
    ObjectType::DATETIMEPATTERN_VALUE,
    ObjectType::CALENDAR,
    ObjectType::SCHEDULE,
    ObjectType::NOTIFICATION_CLASS,
    ObjectType::TREND_LOG,
    ObjectType::EVENT_ENROLLMENT,
    ObjectType::STRUCTURED_VIEW,
];

#[test]
fn a_listed_type_the_server_does_not_create_is_dynamic_creation_not_supported() {
    for kind in supported_object_types(Default::default()) {
        if CREATABLE.contains(&kind) {
            continue;
        }
        for specifier in [
            ObjectSpecifier::Type(kind),
            ObjectSpecifier::Identifier(object(kind, 5)),
        ] {
            let mut db = make_db_with_device_and_ai();
            assert_eq!(
                refusal(create(&mut db, specifier)),
                (
                    ErrorClass::OBJECT,
                    ErrorCode::DYNAMIC_CREATION_NOT_SUPPORTED
                ),
                "{kind:?}"
            );
            assert_eq!(db.len(), 2, "{kind:?}");
        }
    }
}

#[test]
fn an_unlisted_type_is_unsupported_object_type() {
    // Network Security (38) is deleted from the standard and not listed;
    // types from 65 to 1023 fit the identifier but none is implemented here,
    // and 1024 doesn't fit the identifier at all.
    for raw in [38, 65, 127, 1023, 1024] {
        let kind = ObjectType::from_raw(raw);
        assert!(!IMPLEMENTED_OBJECT_TYPES.contains(&kind));
        let mut db = make_db_with_device_and_ai();
        assert_eq!(
            refusal(create(&mut db, ObjectSpecifier::Type(kind))),
            (ErrorClass::OBJECT, ErrorCode::UNSUPPORTED_OBJECT_TYPE),
            "{raw}"
        );
        assert_eq!(db.len(), 2);
    }
}

/// A type newer than the claimed revision is one the device does not
/// support (#2846); at a claim that defines it, Color is listed but not
/// created.
#[test]
fn a_type_newer_than_the_claim_is_unsupported_object_type() {
    use bacnet_types::protocol_revision::ProtocolRevision;
    for &claimed in ProtocolRevision::LADDER {
        for kind in [ObjectType::COLOR, ObjectType::COLOR_TEMPERATURE] {
            for specifier in [
                ObjectSpecifier::Type(kind),
                ObjectSpecifier::Identifier(object(kind, 5)),
            ] {
                let mut db = ObjectDatabase::with_protocol_revision(claimed);
                let code = if claimed >= ProtocolRevision::R24 {
                    ErrorCode::DYNAMIC_CREATION_NOT_SUPPORTED
                } else {
                    ErrorCode::UNSUPPORTED_OBJECT_TYPE
                };
                assert_eq!(
                    refusal(create(&mut db, specifier)),
                    (ErrorClass::OBJECT, code),
                    "{kind:?} at {claimed}"
                );
                assert!(db.is_empty());
            }
        }
    }
}

#[test]
fn an_unlisted_type_is_unsupported_whatever_its_instance() {
    // The type refusal comes first, so the reserved instance doesn't change
    // it (#2171).
    for instance in [5, ObjectIdentifier::WILDCARD_INSTANCE] {
        let mut db = make_db_with_device_and_ai();
        let unlisted = object(ObjectType::from_raw(600), instance);
        assert_eq!(
            refusal(create(&mut db, ObjectSpecifier::Identifier(unlisted))),
            (ErrorClass::OBJECT, ErrorCode::UNSUPPORTED_OBJECT_TYPE),
            "{instance}"
        );
        assert_eq!(db.len(), 2);
    }
}

#[test]
fn the_reserved_instance_is_refused_and_nothing_is_added() {
    for kind in [ObjectType::BINARY_VALUE, ObjectType::ANALOG_VALUE] {
        let mut db = make_db_with_device_and_ai();
        let reserved = object(kind, ObjectIdentifier::WILDCARD_INSTANCE);
        assert_eq!(
            refusal(create(&mut db, ObjectSpecifier::Identifier(reserved))),
            (
                ErrorClass::OBJECT,
                ErrorCode::DYNAMIC_CREATION_NOT_SUPPORTED
            ),
            "{kind:?}"
        );
        assert!(db.get(&reserved).is_none());
        assert!(db.find_by_type(kind).is_empty());
        assert_eq!(db.len(), 2);
    }
    // The last addressable instance is still creatable.
    let mut db = make_db_with_device_and_ai();
    let last = object(
        ObjectType::BINARY_VALUE,
        ObjectIdentifier::MAX_ADDRESSABLE_INSTANCE,
    );
    create(&mut db, ObjectSpecifier::Identifier(last)).unwrap();
    assert!(db.get(&last).is_some());
}

/// An application's own object of a vendor type the Device doesn't list.
struct Vendor(ObjectIdentifier);

impl BACnetObject for Vendor {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.0
    }

    fn object_name(&self) -> &str {
        "vendor-object"
    }

    fn read_property(&self, _: PropertyIdentifier, _: Option<u32>) -> Result<PropertyValue, Error> {
        Err(Error::protocol(
            ErrorClass::PROPERTY,
            ErrorCode::UNKNOWN_PROPERTY,
        ))
    }

    fn write_property(
        &mut self,
        _: PropertyIdentifier,
        _: Option<u32>,
        _: PropertyValue,
        _: Option<u8>,
    ) -> Result<(), Error> {
        Err(Error::protocol(
            ErrorClass::PROPERTY,
            ErrorCode::WRITE_ACCESS_DENIED,
        ))
    }

    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        crate::test_rows::read_only(&[])
    }
}

#[test]
fn an_identifier_in_use_is_refused_before_its_type_is_judged() {
    // Clause 15.3.1.3 looks for the named object first (#2171), so an
    // application's object of an unlisted vendor type is already there,
    // not an unsupported type.
    let mut db = make_db_with_device_and_ai();
    let vendor = object(ObjectType::from_raw(600), 7);
    assert!(!IMPLEMENTED_OBJECT_TYPES.contains(&vendor.object_type()));
    db.add(Box::new(Vendor(vendor))).unwrap();
    assert_eq!(
        refusal(create(&mut db, ObjectSpecifier::Identifier(vendor))),
        (
            ErrorClass::OBJECT,
            ErrorCode::OBJECT_IDENTIFIER_ALREADY_EXISTS
        )
    );
    // A free identifier of the same type is still an unsupported type.
    assert_eq!(
        refusal(create(
            &mut db,
            ObjectSpecifier::Identifier(object(ObjectType::from_raw(600), 8))
        )),
        (ErrorClass::OBJECT, ErrorCode::UNSUPPORTED_OBJECT_TYPE)
    );
    assert_eq!(db.len(), 3);
    assert!(db.get(&vendor).is_some());
}

#[test]
fn delete_object_refuses_a_type_the_server_keeps() {
    // Deleteability belongs to the type (#2179): a server that keeps the
    // vendor type refuses its objects, and a server that doesn't removes
    // them, whatever the object is.
    let mut db = make_db_with_device_and_ai();
    let kept = object(ObjectType::from_raw(600), 3);
    db.add(Box::new(Vendor(kept))).unwrap();
    let mut constructors = crate::server::ObjectTypeRegistry::new();
    constructors.keep_from_deletion(kept.object_type());
    assert!(!constructors.deletes(kept.object_type()));
    let mut request = BytesMut::new();
    DeleteObjectRequest {
        object_identifier: kept,
    }
    .encode(&mut request);
    assert_eq!(
        refusal(delete_object(&mut db, &constructors, &request).map(|_| ())),
        (ErrorClass::OBJECT, ErrorCode::OBJECT_DELETION_NOT_PERMITTED)
    );
    assert!(db.get(&kept).is_some());
    // Without the registry the type is deleteable, as every type but
    // Device and Network Port is.
    delete(&mut db, kept).unwrap();
    assert!(db.get(&kept).is_none());
    let ai = object(ObjectType::ANALOG_INPUT, 1);
    delete(&mut db, ai).unwrap();
    assert!(db.get(&ai).is_none());
}

#[test]
fn delete_object_for_an_absent_object_is_unknown_object_whatever_its_type() {
    let mut db = make_db_with_device_and_ai();
    let device = db.selected_device().unwrap();
    for absent in [
        object(ObjectType::DEVICE, device.instance_number() + 1),
        object(ObjectType::NETWORK_PORT, 9),
        object(ObjectType::ANALOG_INPUT, 9),
    ] {
        assert_eq!(
            refusal(delete(&mut db, absent)),
            (ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT),
            "{absent:?}"
        );
    }
    // The Device itself is present and refuses.
    assert_eq!(
        refusal(delete(&mut db, device)),
        (ErrorClass::OBJECT, ErrorCode::OBJECT_DELETION_NOT_PERMITTED)
    );
    assert_eq!(db.len(), 2);
}
