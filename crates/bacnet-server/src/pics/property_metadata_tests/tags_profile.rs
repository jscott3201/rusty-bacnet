//! The PICS lists the Tags, Profile_Location and Profile_Name rows an object
//! provisions (#1553): all three optional, Tags writable and the profile rows
//! read-only, the local choice their O code allows. Unprovisioned objects
//! list none.
use super::*;
use PropertyIdentifier as P;
use bacnet_objects::color::{ColorObject, ColorTemperatureObject};
use bacnet_objects::lighting::{BinaryLightingOutputObject, LightingOutputObject};
use bacnet_objects::object_profile::ObjectProfile;
use bacnet_objects::object_profile::{TagsPersistence, TagsSnapshot};
use bacnet_objects::traits::BACnetObject;
use bacnet_types::constructed::BACnetNameValue;
use bacnet_types::error::RemoteError;
use std::sync::Arc;

fn profile() -> ObjectProfile {
    ObjectProfile {
        tags: Some(vec![BACnetNameValue::semantic("exhaust")]),
        profile_location: Some("https://example.com/p.xdd".into()),
        profile_name: Some("555-lighting".into()),
    }
}

fn pics(provisioned: bool) -> Pics {
    let mut color = ColorObject::new(1, "CLR-1").unwrap();
    let mut temperature = ColorTemperatureObject::new(1, "CT-1").unwrap();
    let mut lighting = LightingOutputObject::new(1, "LO-1").unwrap();
    let mut binary = BinaryLightingOutputObject::new(1, "BLO-1").unwrap();
    if provisioned {
        color.set_profile(profile()).unwrap();
        temperature.set_profile(profile()).unwrap();
        lighting.set_profile(profile()).unwrap();
        binary.set_profile(profile()).unwrap();
    }
    let objects: [Box<dyn BACnetObject>; 4] = [
        Box::new(color),
        Box::new(temperature),
        Box::new(lighting),
        Box::new(binary),
    ];
    let mut db = ObjectDatabase::with_protocol_revision(
        bacnet_types::protocol_revision::ProtocolRevision::R24,
    );
    for object in objects {
        db.add(object).unwrap();
    }
    generate_pics(&db, &ServerConfig::default(), &PicsConfig::default()).instance_types_only(&db)
}

#[test]
fn pics_lists_provisioned_tags_and_read_only_profile_rows() {
    let rows = [
        (P::TAGS, true),
        (P::PROFILE_LOCATION, false),
        (P::PROFILE_NAME, false),
    ];
    let unprovisioned = pics(false);
    let provisioned = pics(true);
    assert_eq!(provisioned.supported_object_types.len(), 4);
    for support in &unprovisioned.supported_object_types {
        assert!(
            support
                .supported_properties
                .iter()
                .all(|row| rows.iter().all(|(p, _)| row.property_id != *p))
        );
    }
    for support in &provisioned.supported_object_types {
        for (property, writable) in rows {
            let row = property_support(&provisioned, support.object_type, property);
            assert!(row.access.readable, "{property:?}");
            assert_eq!(row.access.writable, writable, "{property:?}");
            assert!(row.access.optional, "{property:?}");
        }
    }
    let text = provisioned.generate_text();
    for (property, _) in rows {
        assert!(text.contains(&property.to_string()), "{property:?}");
    }
}

struct SavedEmpty;

impl TagsPersistence for SavedEmpty {
    fn load(
        &self,
        _: ObjectIdentifier,
    ) -> Result<Option<TagsSnapshot>, bacnet_types::error::Error> {
        Ok(Some(TagsSnapshot {
            tags: Some(vec![]),
            description: None,
            zone: Default::default(),
        }))
    }

    fn save(
        &self,
        _: ObjectIdentifier,
        _: &TagsSnapshot,
    ) -> Result<(), bacnet_types::error::Error> {
        panic!("provisioning and PICS must not save configuration")
    }
}

#[test]
fn saved_tags_do_not_provision_rows_and_each_profile_row_remains_independent() {
    for mask in 0..8 {
        let configured = ObjectProfile {
            tags: (mask & 1 != 0).then(|| vec![BACnetNameValue::semantic("configured")]),
            profile_location: (mask & 2 != 0).then(|| "https://example.com/p.xdd".into()),
            profile_name: (mask & 4 != 0).then(|| "555-profile".into()),
        };
        macro_rules! build {
            ($ty:ty) => {{
                let mut object =
                    <$ty>::with_tags_persistence(1, stringify!($ty), Arc::new(SavedEmpty)).unwrap();
                object.set_profile(configured.clone()).unwrap();
                // Removing and reprovisioning must retain the saved-empty override.
                object.set_profile(ObjectProfile::default()).unwrap();
                object.set_profile(configured.clone()).unwrap();
                Box::new(object) as Box<dyn BACnetObject>
            }};
        }
        let mut db = ObjectDatabase::with_protocol_revision(
            bacnet_types::protocol_revision::ProtocolRevision::R24,
        );
        for mut object in [
            build!(ColorObject),
            build!(ColorTemperatureObject),
            build!(LightingOutputObject),
            build!(BinaryLightingOutputObject),
        ] {
            for (bit, property) in [(1, P::TAGS), (2, P::PROFILE_LOCATION), (4, P::PROFILE_NAME)] {
                assert_eq!(
                    bacnet_objects::property_metadata::has_property(
                        &object.property_metadata(),
                        property
                    ),
                    mask & bit != 0
                );
                let read = object.read_property(property, None);
                if mask & bit == 0 {
                    assert!(
                        matches!(read, Err(bacnet_types::error::Error::Remote(RemoteError::Error { code, .. })) if code == bacnet_types::enums::ErrorCode::UNKNOWN_PROPERTY)
                    );
                } else if property == P::TAGS {
                    assert_eq!(read.unwrap(), PropertyValue::List(vec![]));
                } else {
                    let result = object.write_property(
                        property,
                        None,
                        PropertyValue::CharacterString("555-other".into()),
                        None,
                    );
                    assert!(
                        matches!(result, Err(bacnet_types::error::Error::Remote(RemoteError::Error { code, .. })) if code == bacnet_types::enums::ErrorCode::WRITE_ACCESS_DENIED)
                    );
                }
            }
            db.add(object).unwrap();
        }
        let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default())
            .instance_types_only(&db);
        for support in &pics.supported_object_types {
            for (bit, property) in [(1, P::TAGS), (2, P::PROFILE_LOCATION), (4, P::PROFILE_NAME)] {
                let row = support
                    .supported_properties
                    .iter()
                    .find(|row| row.property_id == property);
                assert_eq!(row.is_some(), mask & bit != 0);
                if let Some(row) = row {
                    assert!(row.access.optional && row.access.readable);
                    assert_eq!(row.access.writable, property == P::TAGS);
                }
            }
        }
    }
}

#[test]
fn value_profile_masks_and_saved_empty_are_independent_of_present_value_mode() {
    use bacnet_objects::analog::AnalogValueObject;
    use bacnet_objects::binary::BinaryValueObject;
    use bacnet_objects::multistate::MultiStateValueObject;
    use bacnet_objects::present_value_access::PresentValueAccess as Access;
    use bacnet_types::enums::EngineeringUnits;
    for access in [Access::Commandable, Access::Writable, Access::ReadOnly] {
        for mask in 0..8 {
            let configured = ObjectProfile {
                tags: (mask & 1 != 0).then(|| vec![BACnetNameValue::semantic("configured")]),
                profile_location: (mask & 2 != 0).then(|| "https://example.com/p.xdd".into()),
                profile_name: (mask & 4 != 0).then(|| "555-value".into()),
            };
            macro_rules! build {
                ($ctor:expr_2021) => {{
                    let mut object = $ctor.unwrap();
                    object.set_profile(configured.clone()).unwrap();
                    object.set_profile(ObjectProfile::default()).unwrap();
                    object.set_profile(configured.clone()).unwrap();
                    Box::new(object) as Box<dyn BACnetObject>
                }};
            }
            // Separate PICS per mode prevents type-level union from hiding a gap.
            let mut db = ObjectDatabase::with_protocol_revision(
                bacnet_types::protocol_revision::ProtocolRevision::R24,
            );
            for object in [
                build!(AnalogValueObject::with_tags_persistence(
                    1,
                    "AV",
                    EngineeringUnits::NO_UNITS,
                    access,
                    Arc::new(SavedEmpty)
                )),
                build!(BinaryValueObject::with_tags_persistence(
                    1,
                    "BV",
                    access,
                    Arc::new(SavedEmpty)
                )),
                build!(MultiStateValueObject::with_tags_persistence(
                    1,
                    "MSV",
                    3,
                    access,
                    Arc::new(SavedEmpty)
                )),
            ] {
                for (bit, property) in
                    [(1, P::TAGS), (2, P::PROFILE_LOCATION), (4, P::PROFILE_NAME)]
                {
                    assert_eq!(
                        bacnet_objects::property_metadata::has_property(
                            &object.property_metadata(),
                            property
                        ),
                        mask & bit != 0
                    );
                    let read = object.read_property(property, None);
                    if mask & bit == 0 {
                        assert!(
                            matches!(read, Err(bacnet_types::error::Error::Remote(RemoteError::Error { code, .. })) if code == bacnet_types::enums::ErrorCode::UNKNOWN_PROPERTY)
                        );
                    } else if property == P::TAGS {
                        assert_eq!(read.unwrap(), PropertyValue::List(vec![]));
                    }
                }
                db.add(object).unwrap();
            }
            let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default())
                .instance_types_only(&db);
            assert_eq!(pics.supported_object_types.len(), 3);
            for support in &pics.supported_object_types {
                for (bit, property) in
                    [(1, P::TAGS), (2, P::PROFILE_LOCATION), (4, P::PROFILE_NAME)]
                {
                    let rows: Vec<_> = support
                        .supported_properties
                        .iter()
                        .filter(|row| row.property_id == property)
                        .collect();
                    assert_eq!(rows.len(), usize::from(mask & bit != 0));
                    if let Some(row) = rows.first() {
                        assert!(row.access.optional && row.access.readable);
                        assert_eq!(row.access.writable, property == P::TAGS);
                    }
                }
            }
        }
    }
}

#[test]
fn input_profile_masks_and_saved_empty_are_independent_of_out_of_service() {
    use bacnet_objects::analog::AnalogInputObject;
    use bacnet_objects::binary::BinaryInputObject;
    use bacnet_objects::multistate::MultiStateInputObject;
    use bacnet_types::enums::EngineeringUnits;
    for out_of_service in [false, true] {
        for mask in 0..8 {
            let configured = ObjectProfile {
                tags: (mask & 1 != 0).then(|| vec![BACnetNameValue::semantic("configured")]),
                profile_location: (mask & 2 != 0).then(|| "https://example.com/p.xdd".into()),
                profile_name: (mask & 4 != 0).then(|| "555-input".into()),
            };
            macro_rules! build {
                ($ctor:expr_2021) => {{
                    let mut object = $ctor.unwrap();
                    object.set_profile(configured.clone()).unwrap();
                    object.set_profile(ObjectProfile::default()).unwrap();
                    object.set_profile(configured.clone()).unwrap();
                    object
                        .write_property(
                            P::OUT_OF_SERVICE,
                            None,
                            PropertyValue::Boolean(out_of_service),
                            None,
                        )
                        .unwrap();
                    Box::new(object) as Box<dyn BACnetObject>
                }};
            }
            let mut db = ObjectDatabase::with_protocol_revision(
                bacnet_types::protocol_revision::ProtocolRevision::R24,
            );
            for object in [
                build!(AnalogInputObject::with_tags_persistence(
                    1,
                    "AI",
                    EngineeringUnits::NO_UNITS,
                    Arc::new(SavedEmpty)
                )),
                build!(BinaryInputObject::with_tags_persistence(
                    1,
                    "BI",
                    Arc::new(SavedEmpty)
                )),
                build!(MultiStateInputObject::with_tags_persistence(
                    1,
                    "MSI",
                    3,
                    Arc::new(SavedEmpty)
                )),
            ] {
                for (bit, property) in
                    [(1, P::TAGS), (2, P::PROFILE_LOCATION), (4, P::PROFILE_NAME)]
                {
                    assert_eq!(
                        bacnet_objects::property_metadata::has_property(
                            &object.property_metadata(),
                            property
                        ),
                        mask & bit != 0
                    );
                    let read = object.read_property(property, None);
                    if mask & bit == 0 {
                        assert!(
                            matches!(read, Err(bacnet_types::error::Error::Remote(RemoteError::Error { code, .. })) if code == bacnet_types::enums::ErrorCode::UNKNOWN_PROPERTY)
                        );
                    } else if property == P::TAGS {
                        assert_eq!(read.unwrap(), PropertyValue::List(vec![]));
                    }
                }
                db.add(object).unwrap();
            }
            let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default())
                .instance_types_only(&db);
            assert_eq!(pics.supported_object_types.len(), 3);
            for support in &pics.supported_object_types {
                for (bit, property) in
                    [(1, P::TAGS), (2, P::PROFILE_LOCATION), (4, P::PROFILE_NAME)]
                {
                    let rows: Vec<_> = support
                        .supported_properties
                        .iter()
                        .filter(|row| row.property_id == property)
                        .collect();
                    assert_eq!(rows.len(), usize::from(mask & bit != 0));
                    if let Some(row) = rows.first() {
                        assert!(row.access.optional && row.access.readable);
                        assert_eq!(row.access.writable, property == P::TAGS);
                    }
                }
            }
        }
    }
}

#[test]
fn output_profile_masks_and_saved_empty_are_independent_of_out_of_service() {
    use bacnet_objects::analog::AnalogOutputObject;
    use bacnet_objects::binary::BinaryOutputObject;
    use bacnet_objects::multistate::MultiStateOutputObject;
    use bacnet_types::enums::EngineeringUnits;
    for out_of_service in [false, true] {
        for mask in 0..8 {
            let configured = ObjectProfile {
                tags: (mask & 1 != 0).then(|| vec![BACnetNameValue::semantic("configured")]),
                profile_location: (mask & 2 != 0).then(|| "https://example.com/p.xdd".into()),
                profile_name: (mask & 4 != 0).then(|| "555-input".into()),
            };
            macro_rules! build {
                ($ctor:expr_2021) => {{
                    let mut object = $ctor.unwrap();
                    object.set_profile(configured.clone()).unwrap();
                    object.set_profile(ObjectProfile::default()).unwrap();
                    object.set_profile(configured.clone()).unwrap();
                    object
                        .write_property(
                            P::OUT_OF_SERVICE,
                            None,
                            PropertyValue::Boolean(out_of_service),
                            None,
                        )
                        .unwrap();
                    Box::new(object) as Box<dyn BACnetObject>
                }};
            }
            let mut db = ObjectDatabase::with_protocol_revision(
                bacnet_types::protocol_revision::ProtocolRevision::R24,
            );
            for object in [
                build!(AnalogOutputObject::with_tags_persistence(
                    1,
                    "AO",
                    EngineeringUnits::NO_UNITS,
                    Arc::new(SavedEmpty)
                )),
                build!(BinaryOutputObject::with_tags_persistence(
                    1,
                    "BO",
                    Arc::new(SavedEmpty)
                )),
                build!(MultiStateOutputObject::with_tags_persistence(
                    1,
                    "MSO",
                    3,
                    Arc::new(SavedEmpty)
                )),
            ] {
                for (bit, property) in
                    [(1, P::TAGS), (2, P::PROFILE_LOCATION), (4, P::PROFILE_NAME)]
                {
                    assert_eq!(
                        bacnet_objects::property_metadata::has_property(
                            &object.property_metadata(),
                            property
                        ),
                        mask & bit != 0
                    );
                    let read = object.read_property(property, None);
                    if mask & bit == 0 {
                        assert!(
                            matches!(read, Err(bacnet_types::error::Error::Remote(RemoteError::Error { code, .. })) if code == bacnet_types::enums::ErrorCode::UNKNOWN_PROPERTY)
                        );
                    } else if property == P::TAGS {
                        assert_eq!(read.unwrap(), PropertyValue::List(vec![]));
                    }
                }
                db.add(object).unwrap();
            }
            let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default())
                .instance_types_only(&db);
            assert_eq!(pics.supported_object_types.len(), 3);
            for support in &pics.supported_object_types {
                for (bit, property) in
                    [(1, P::TAGS), (2, P::PROFILE_LOCATION), (4, P::PROFILE_NAME)]
                {
                    let rows: Vec<_> = support
                        .supported_properties
                        .iter()
                        .filter(|row| row.property_id == property)
                        .collect();
                    assert_eq!(rows.len(), usize::from(mask & bit != 0));
                    if let Some(row) = rows.first() {
                        assert!(row.access.optional && row.access.readable);
                        assert_eq!(row.access.writable, property == P::TAGS);
                    }
                }
            }
        }
    }
}

#[test]
fn device_profile_masks_and_saved_empty_retain_optional_pics_rows() {
    use bacnet_objects::device::{DeviceConfig, DeviceObject};
    for mask in 0..8 {
        let configured = ObjectProfile {
            tags: (mask & 1 != 0).then(|| vec![BACnetNameValue::semantic("configured")]),
            profile_location: (mask & 2 != 0).then(|| "https://example.com/p.xdd".into()),
            profile_name: (mask & 4 != 0).then(|| "555-device".into()),
        };
        let mut object =
            DeviceObject::with_tags_persistence(DeviceConfig::default(), Arc::new(SavedEmpty))
                .unwrap();
        object.set_profile(configured.clone()).unwrap();
        object.set_profile(ObjectProfile::default()).unwrap();
        object.set_profile(configured).unwrap();
        if mask & 1 != 0 {
            assert_eq!(
                object.read_property(P::TAGS, Some(0)).unwrap(),
                bacnet_types::primitives::PropertyValue::Unsigned(0)
            );
        }
        let mut db = ObjectDatabase::with_protocol_revision(
            bacnet_types::protocol_revision::ProtocolRevision::R24,
        );
        db.add(Box::new(object)).unwrap();
        let pics = generate_pics(&db, &ServerConfig::default(), &PicsConfig::default())
            .instance_types_only(&db);
        let device = pics
            .supported_object_types
            .iter()
            .find(|o| o.object_type == ObjectType::DEVICE)
            .unwrap();
        for (bit, p) in [(1, P::TAGS), (2, P::PROFILE_LOCATION), (4, P::PROFILE_NAME)] {
            let row = device
                .supported_properties
                .iter()
                .find(|r| r.property_id == p);
            assert_eq!(row.is_some(), mask & bit != 0);
            if let Some(row) = row {
                assert!(row.access.optional && row.access.readable);
                assert_eq!(row.access.writable, p == P::TAGS);
            }
        }
        assert!(
            !device
                .supported_properties
                .iter()
                .any(|r| r.property_id == P::DEPLOYED_PROFILE_LOCATION)
        );
    }
}
