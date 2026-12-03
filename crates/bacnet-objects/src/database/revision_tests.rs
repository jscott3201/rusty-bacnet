//! The claimed Protocol_Revision at the database (#2846): what each step of
//! the ladder lets in, and the guard that nothing a device declares or
//! holds is newer than its claim.

use std::borrow::Cow;

use super::*;
use crate::catalogue::representatives;
use crate::color::{ColorObject, ColorTemperatureObject};
use crate::device::{DeviceConfig, DeviceObject, IMPLEMENTED_OBJECT_TYPES};
use crate::device_identity::{DeviceIdentity, build_database_with_extra};
use crate::lighting::{BinaryLightingOutputObject, ColorLink, LightingOutputObject};
use crate::property_metadata::{
    PropertyConformance, PropertyMetadata, PropertyWriteCapability, check_revision,
};
use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

const R22: ProtocolRevision = ProtocolRevision::R22;
const R23: ProtocolRevision = ProtocolRevision::R23;
const R24: ProtocolRevision = ProtocolRevision::R24;

fn revision_error(result: Result<(), Error>) -> RevisionError {
    match result {
        Err(Error::Revision(error)) => error,
        other => panic!("expected a revision refusal, got {other:?}"),
    }
}

fn color(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::COLOR, instance).unwrap()
}

fn trimmed_output() -> LightingOutputObject {
    let mut output = LightingOutputObject::new(1, "LO-trim").unwrap();
    output.set_high_end_trim(Some(90.0)).unwrap();
    output
}

fn linked_output() -> LightingOutputObject {
    let mut output = LightingOutputObject::new(2, "LO-colour").unwrap();
    output
        .set_color_link(Some(ColorLink::new(color(1))))
        .unwrap();
    output
}

fn linked_binary_output() -> BinaryLightingOutputObject {
    let mut output = BinaryLightingOutputObject::new(1, "BLO-colour").unwrap();
    output
        .set_color_link(Some(ColorLink::new(color(1))))
        .unwrap();
    output
}

/// A Lighting Output with everything revision 24 added to it: both trims,
/// the trim fade time, and a colour link with its override.
fn provisioned_output() -> LightingOutputObject {
    let mut output = LightingOutputObject::new(3, "LO-full").unwrap();
    output.set_high_end_trim(Some(90.0)).unwrap();
    output.set_low_end_trim(Some(10.0)).unwrap();
    output.set_trim_fade_time(2000).unwrap();
    output.set_color_link(Some(overridden_link())).unwrap();
    output
}

/// A Binary Lighting Output with its colour link and override.
fn provisioned_binary_output() -> BinaryLightingOutputObject {
    let mut output = BinaryLightingOutputObject::new(3, "BLO-full").unwrap();
    output.set_color_link(Some(overridden_link())).unwrap();
    output
}

fn overridden_link() -> ColorLink {
    ColorLink {
        color_override: Some(crate::lighting::ColorOverride {
            active: true,
            reference: ObjectIdentifier::new(ObjectType::COLOR_TEMPERATURE, 1).unwrap(),
        }),
        ..ColorLink::new(color(1))
    }
}

/// The rows of `object` whose identifier a later revision than 22 added,
/// by the identifier alone: the table in `bacnet-types`, not the marks.
fn newer_rows(object: &dyn BACnetObject) -> Vec<PropertyIdentifier> {
    object
        .property_metadata()
        .iter()
        .map(|row| row.property_identifier)
        .filter(|property| ProtocolRevision::introducing_property(*property) > R22)
        .collect()
}

/// Every object that needs revision 24, with what its refusal names.
fn needs_24() -> Vec<(Box<dyn BACnetObject>, Option<PropertyIdentifier>)> {
    vec![
        (Box::new(ColorObject::new(1, "C-1").unwrap()), None),
        (
            Box::new(ColorTemperatureObject::new(1, "CT-1").unwrap()),
            None,
        ),
        (
            Box::new(trimmed_output()),
            Some(PropertyIdentifier::HIGH_END_TRIM),
        ),
        (
            Box::new(linked_output()),
            Some(PropertyIdentifier::COLOR_REFERENCE),
        ),
        (
            Box::new(linked_binary_output()),
            Some(PropertyIdentifier::COLOR_REFERENCE),
        ),
    ]
}

#[test]
fn a_database_claims_22_unless_told_otherwise() {
    assert_eq!(ObjectDatabase::new().protocol_revision(), R22);
    assert_eq!(ObjectDatabase::default().protocol_revision(), R22);
    for &step in ProtocolRevision::LADDER {
        assert_eq!(
            ObjectDatabase::with_protocol_revision(step).protocol_revision(),
            step
        );
    }
}

#[test]
fn an_object_newer_than_the_claim_is_refused_naming_the_revision_to_claim() {
    for claimed in [R22, R23] {
        for (object, property) in needs_24() {
            let mut db = ObjectDatabase::with_protocol_revision(claimed);
            let object_type = object.object_identifier().object_type();
            let expected = match property {
                None => RevisionError::ObjectType {
                    object_type,
                    claimed,
                    needs: Some(R24),
                },
                Some(property) => RevisionError::Property {
                    object_type,
                    property,
                    claimed,
                    needs: R24,
                },
            };
            assert_eq!(revision_error(db.check_addable(object.as_ref())), expected);
            assert_eq!(revision_error(db.add(object)), expected);
            assert!(db.is_empty(), "a refused object is not held");
            assert_eq!(db.database_revision(), 0, "and moves nothing");
        }
    }
}

#[test]
fn a_claim_of_24_takes_them_all() {
    let mut db = ObjectDatabase::with_protocol_revision(R24);
    for (object, _) in needs_24() {
        db.add(object).unwrap();
    }
    assert_eq!(db.len(), needs_24().len());
}

#[test]
fn a_plain_lighting_output_fits_every_claim() {
    for &step in ProtocolRevision::LADDER {
        let mut db = ObjectDatabase::with_protocol_revision(step);
        db.add(Box::new(LightingOutputObject::new(1, "LO").unwrap()))
            .unwrap();
        db.add(Box::new(BinaryLightingOutputObject::new(1, "BLO").unwrap()))
            .unwrap();
    }
}

#[test]
fn the_claim_rises_freely_and_falls_only_past_what_is_held() {
    let mut db = ObjectDatabase::new();
    db.set_protocol_revision(R24).unwrap();
    db.add(Box::new(ColorObject::new(1, "C-1").unwrap()))
        .unwrap();
    for lower in [R22, R23] {
        assert_eq!(
            revision_error(db.set_protocol_revision(lower)),
            RevisionError::ObjectType {
                object_type: ObjectType::COLOR,
                claimed: lower,
                needs: Some(R24),
            }
        );
        assert_eq!(
            db.protocol_revision(),
            R24,
            "a refused change changes nothing"
        );
    }
    db.remove(&color(1)).unwrap();
    db.set_protocol_revision(R22).unwrap();
    assert_eq!(db.protocol_revision(), R22);
}

fn device(instance: u32, revision: ProtocolRevision) -> Box<DeviceObject> {
    Box::new(
        DeviceObject::new(DeviceConfig {
            identity: DeviceIdentity::new(instance, 0)
                .unwrap()
                .with_protocol_revision(revision),
            ..DeviceConfig::default()
        })
        .unwrap(),
    )
}

/// No Device moves the claim (#2846 review): one built for another claim
/// is refused as the first Device, beside another and as a replacement,
/// and the database and its claim are as they were.
#[test]
fn a_device_of_another_claim_is_refused_and_never_moves_the_claim() {
    for &claimed in ProtocolRevision::LADDER {
        for &stated in ProtocolRevision::LADDER {
            let mismatch = RevisionError::Mismatch {
                device: u64::from(stated.get()),
                claimed,
            };
            let mut db = ObjectDatabase::with_protocol_revision(claimed);
            // First Device.
            let first = db.add(device(7, stated));
            if stated == claimed {
                first.unwrap();
                continue;
            }
            assert_eq!(revision_error(first), mismatch);
            assert_eq!(
                revision_error(db.check_addable(device(7, stated).as_ref())),
                mismatch
            );
            assert!(db.is_empty());
            assert_eq!(db.protocol_revision(), claimed);
            // Beside the database's own Device, and in its place.
            db.add(device(7, claimed)).unwrap();
            assert_eq!(revision_error(db.add(device(8, stated))), mismatch);
            assert_eq!(revision_error(db.add(device(7, stated))), mismatch);
            assert_eq!(db.len(), 1);
            assert_eq!(db.protocol_revision(), claimed);
            assert_eq!(
                db.get(&ObjectIdentifier::new(ObjectType::DEVICE, 7).unwrap())
                    .unwrap()
                    .read_property(PropertyIdentifier::PROTOCOL_REVISION, None)
                    .unwrap(),
                PropertyValue::Unsigned(u64::from(claimed.get()))
            );
            // Nor does the claim move away from a held Device.
            assert_eq!(
                revision_error(db.set_protocol_revision(stated)),
                RevisionError::Mismatch {
                    device: u64::from(claimed.get()),
                    claimed: stated,
                }
            );
            assert_eq!(db.protocol_revision(), claimed);
        }
    }
}

/// The route the review found: a Device claiming 24 added to a database
/// claiming 22 used to raise the claim, and a Color object then went in
/// under a Device that still said 22 elsewhere. Now neither goes in.
#[test]
fn a_device_claiming_24_does_not_open_a_database_claiming_22_to_color() {
    let mut db = ObjectDatabase::new();
    db.add(device(7, R22)).unwrap();
    assert!(db.add(device(7, R24)).is_err());
    assert!(db.add(device(8, R24)).is_err());
    assert_eq!(db.protocol_revision(), R22);
    assert_eq!(
        revision_error(db.add(Box::new(ColorObject::new(1, "C-1").unwrap()))),
        RevisionError::ObjectType {
            object_type: ObjectType::COLOR,
            claimed: R22,
            needs: Some(R24),
        }
    );
    // The explicit way: no Device of the old claim, then the claim, then
    // a Device built for it.
    db.remove(&ObjectIdentifier::new(ObjectType::DEVICE, 7).unwrap())
        .unwrap();
    db.set_protocol_revision(R24).unwrap();
    db.add(device(7, R24)).unwrap();
    db.add(Box::new(ColorObject::new(1, "C-1").unwrap()))
        .unwrap();
    // And down again only past what is held.
    assert!(db.set_protocol_revision(R22).is_err());
    assert!(db.add(device(7, R22)).is_err());
    assert_eq!(db.protocol_revision(), R24);
}

/// From a server's or an endpoint's start to its stop the claim is fixed:
/// every change is refused while the database is bound to a local Device,
/// the one to the claim it has included, and taken again once released.
#[test]
fn the_claim_is_fixed_while_the_database_is_served() {
    let served = ObjectIdentifier::new(ObjectType::DEVICE, 7).unwrap();
    for with_device in [true, false] {
        let mut db = ObjectDatabase::new();
        if with_device {
            db.add(device(7, R22)).unwrap();
        }
        db.bind_local_device_internal(Some(served));
        if with_device {
            db.remove(&served).unwrap();
        }
        for &to in ProtocolRevision::LADDER {
            assert_eq!(
                revision_error(db.set_protocol_revision(to)),
                RevisionError::Serving { claimed: R22 }
            );
        }
        assert_eq!(db.protocol_revision(), R22);
        assert!(
            db.add(Box::new(ColorObject::new(1, "C-1").unwrap()))
                .is_err()
        );
        assert!(db.add(device(7, R24)).is_err());
        db.bind_local_device_internal(None);
        db.set_protocol_revision(R24).unwrap();
        assert_eq!(db.protocol_revision(), R24);
    }
}

/// An application's own Device type brings no claim: the database keeps
/// its own, whatever that Device states.
#[test]
fn an_applications_own_device_brings_no_claim() {
    let row = row(PropertyIdentifier::PROTOCOL_REVISION);
    let oid = ObjectIdentifier::new(ObjectType::DEVICE, 9).unwrap();
    for stated in [
        PropertyValue::Unsigned(0),
        PropertyValue::Unsigned(30),
        PropertyValue::Null,
    ] {
        let mut db = ObjectDatabase::with_protocol_revision(R23);
        db.add(Box::new(Custom(oid, [row], Some(stated)))).unwrap();
        assert_eq!(db.protocol_revision(), R23);
        // It doesn't count as the Device that fixed the claim either.
        db.set_protocol_revision(R24).unwrap();
    }
}

/// An application's own object: any type, and one row of any revision.
struct Custom(
    ObjectIdentifier,
    [PropertyMetadata; 1],
    Option<PropertyValue>,
);

impl BACnetObject for Custom {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.0
    }
    fn object_name(&self) -> &str {
        "custom"
    }
    fn read_property(
        &self,
        property: PropertyIdentifier,
        _index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        match &self.2 {
            Some(value) if property == self.1[0].property_identifier => Ok(value.clone()),
            _ => Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            )),
        }
    }
    fn write_property(
        &mut self,
        _property: PropertyIdentifier,
        _index: Option<u32>,
        _value: PropertyValue,
        _priority: Option<u8>,
    ) -> Result<(), Error> {
        Err(Error::protocol(
            ErrorClass::PROPERTY,
            ErrorCode::WRITE_ACCESS_DENIED,
        ))
    }
    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        Cow::Borrowed(&self.1)
    }
}

fn row(property: PropertyIdentifier) -> PropertyMetadata {
    PropertyMetadata::new(
        property,
        PropertyConformance::Optional,
        None,
        PropertyWriteCapability::ReadOnly,
    )
}

#[test]
fn an_applications_own_object_follows_the_same_rules() {
    let vendor = ObjectIdentifier::new(ObjectType::from_raw(300), 1).unwrap();
    let description = row(PropertyIdentifier::DESCRIPTION);
    // A vendor's type belongs to no revision.
    let mut db = ObjectDatabase::new();
    db.add(Box::new(Custom(vendor, [description], None)))
        .unwrap();
    // Its row marked for a later revision is refused below it.
    let marked = description.since(R23);
    let mut db = ObjectDatabase::new();
    assert_eq!(
        revision_error(db.add(Box::new(Custom(vendor, [marked], None)))),
        RevisionError::Property {
            object_type: vendor.object_type(),
            property: PropertyIdentifier::DESCRIPTION,
            claimed: R22,
            needs: R23,
        }
    );
    let mut db = ObjectDatabase::with_protocol_revision(R23);
    db.add(Box::new(Custom(vendor, [marked], None))).unwrap();
    // A standard type number no step of the ladder defines.
    let unknown = ObjectIdentifier::new(ObjectType::from_raw(65), 1).unwrap();
    let mut db = ObjectDatabase::with_protocol_revision(R24);
    assert_eq!(
        revision_error(db.add(Box::new(Custom(unknown, [description], None)))),
        RevisionError::ObjectType {
            object_type: unknown.object_type(),
            claimed: R24,
            needs: None,
        }
    );
}

fn bits(value: PropertyValue) -> (usize, Vec<usize>) {
    let PropertyValue::BitString { unused_bits, data } = value else {
        panic!("a bit string, not {value:?}");
    };
    let len = data.len() * 8 - usize::from(unused_bits);
    let set = (0..data.len() * 8)
        .filter(|bit| data[bit / 8] & (0x80 >> (bit % 8)) != 0)
        .collect();
    (len, set)
}

/// The guard (#2846): at each step of the ladder, a device built from one
/// identity declares that revision, declares both bit strings at that
/// revision's length with no bit past it, lists exactly the implemented
/// types the revision defines, takes every catalogue object of such a type
/// and no other, and holds no row newer than the claim.
#[test]
fn nothing_declared_or_held_is_newer_than_the_claim_at_any_step() {
    for &step in ProtocolRevision::LADDER {
        let identity = DeviceIdentity::new(1, 0)
            .unwrap()
            .with_name("Device")
            .with_services(crate::device::EXECUTED_SERVICES)
            .with_protocol_revision(step);
        // The catalogue, and the two lighting outputs with everything
        // revision 24 added to them, which the catalogue's plain ones lack.
        let mut pool = representatives();
        pool.push(Box::new(provisioned_output()));
        pool.push(Box::new(provisioned_binary_output()));
        // What fits is judged here by type and by identifier, not by the
        // rows' own marks, which are what this test guards.
        let (fits, newer): (Vec<_>, Vec<_>) = pool
            .into_iter()
            .filter(|object| object.object_identifier().object_type() != ObjectType::DEVICE)
            .partition(|object| {
                step.defines_object_type(object.object_identifier().object_type())
                    && newer_rows(object.as_ref())
                        .iter()
                        .all(|row| ProtocolRevision::introducing_property(*row) <= step)
            });
        assert_eq!(newer.is_empty(), step >= R24, "step {step}");
        if step < R24 {
            assert_eq!(
                newer.len(),
                4,
                "two colour objects, two provisioned outputs"
            );
        }

        // One newer object refuses the whole build, naming its revision.
        for object in newer {
            let object_type = object.object_identifier().object_type();
            let rows = newer_rows(object.as_ref());
            let refused = build_database_with_extra(&identity, vec![object]).map(|_| ());
            match revision_error(refused) {
                RevisionError::ObjectType {
                    object_type: named,
                    claimed,
                    needs,
                } => {
                    assert_eq!((named, claimed), (object_type, step));
                    assert_eq!(needs, ProtocolRevision::introducing(object_type));
                }
                RevisionError::Property {
                    object_type: named,
                    property,
                    claimed,
                    needs,
                } => {
                    assert_eq!((named, claimed, needs), (object_type, step, R24));
                    assert!(rows.contains(&property), "{property}");
                }
                other => panic!("{other:?}"),
            }
        }

        let held = fits.len();
        let db = build_database_with_extra(&identity, fits).unwrap();
        assert_eq!(db.protocol_revision(), step);
        identity.validate_database(&db).unwrap();
        assert_eq!(db.len(), held + 1);

        let device = db.get(&identity.device_oid()).unwrap();
        identity.validate_device(device).unwrap();
        let read = |property| device.read_property(property, None).unwrap();
        assert_eq!(
            read(PropertyIdentifier::PROTOCOL_REVISION),
            PropertyValue::Unsigned(u64::from(step.get()))
        );

        let (len, set) = bits(read(PropertyIdentifier::PROTOCOL_OBJECT_TYPES_SUPPORTED));
        assert_eq!(len, step.object_types_supported_bits(), "step {step}");
        let expected: Vec<usize> = IMPLEMENTED_OBJECT_TYPES
            .iter()
            .filter(|object_type| step.defines_object_type(**object_type))
            .map(|object_type| object_type.to_raw() as usize)
            .collect();
        assert_eq!(set, expected, "step {step}");
        assert!(set.iter().all(|bit| *bit < len));

        let (len, set) = bits(read(PropertyIdentifier::PROTOCOL_SERVICES_SUPPORTED));
        assert_eq!(len, step.services_supported_bits(), "step {step}");
        assert!(!set.is_empty() && set.iter().all(|bit| *bit < len));

        for (oid, object) in db.iter_objects() {
            assert!(step.defines_object_type(oid.object_type()), "{oid:?}");
            let rows = object.property_metadata();
            assert!(rows.iter().all(|row| row.revision <= step), "{oid:?}");
            for row in rows.iter() {
                // By the identifier alone, and the mark agrees with it.
                let needs = ProtocolRevision::introducing_property(row.property_identifier);
                assert!(needs <= step, "{oid:?} {}", row.property_identifier);
                // (a type that is itself newer needs no mark on its rows).
                let of_type = ProtocolRevision::introducing(oid.object_type()).unwrap();
                assert!(
                    row.revision.max(of_type) >= needs,
                    "{oid:?} {}",
                    row.property_identifier
                );
            }
            check_revision(step, oid.object_type(), &rows).unwrap();
        }
        if step >= R24 {
            // Every row revision 24 added to the two outputs is held.
            for property in [
                PropertyIdentifier::HIGH_END_TRIM,
                PropertyIdentifier::LOW_END_TRIM,
                PropertyIdentifier::TRIM_FADE_TIME,
                PropertyIdentifier::COLOR_REFERENCE,
                PropertyIdentifier::COLOR_OVERRIDE,
                PropertyIdentifier::OVERRIDE_COLOR_REFERENCE,
            ] {
                assert!(
                    newer_rows(&provisioned_output()).contains(&property),
                    "{property}"
                );
            }
            assert_eq!(newer_rows(&provisioned_binary_output()).len(), 3);
        }
    }
}

/// A row of a property a later revision added is kept out by its
/// identifier, with or without the mark the object's metadata gives it:
/// the check takes the later of the two.
#[test]
fn an_unmarked_row_of_a_newer_property_is_still_refused() {
    let oid = ObjectIdentifier::new(ObjectType::LIGHTING_OUTPUT, 9).unwrap();
    for property in [
        PropertyIdentifier::HIGH_END_TRIM,
        PropertyIdentifier::COLOR_REFERENCE,
        PropertyIdentifier::ADDITIONAL_REFERENCE_PORTS,
        PropertyIdentifier::SC_PRIMARY_HUB_URI,
    ] {
        let unmarked = row(property);
        assert_eq!(unmarked.revision, R22, "no mark");
        for claimed in [R22, R23] {
            let mut db = ObjectDatabase::with_protocol_revision(claimed);
            assert_eq!(
                revision_error(db.add(Box::new(Custom(oid, [unmarked], None)))),
                RevisionError::Property {
                    object_type: ObjectType::LIGHTING_OUTPUT,
                    property,
                    claimed,
                    needs: R24,
                }
            );
        }
        let mut db = ObjectDatabase::with_protocol_revision(R24);
        db.add(Box::new(Custom(oid, [unmarked], None))).unwrap();
    }
    // A vendor's property belongs to no revision.
    let mut db = ObjectDatabase::new();
    db.add(Box::new(Custom(
        oid,
        [row(PropertyIdentifier::from_raw(600))],
        None,
    )))
    .unwrap();
}

#[test]
fn the_object_types_string_is_63_bits_at_22_and_65_at_24() {
    let device = |revision| {
        DeviceObject::new(DeviceConfig {
            identity: DeviceIdentity::default().with_protocol_revision(revision),
            ..DeviceConfig::default()
        })
        .unwrap()
    };
    let read = |revision| {
        device(revision)
            .read_property(PropertyIdentifier::PROTOCOL_OBJECT_TYPES_SUPPORTED, None)
            .unwrap()
    };
    let (len, set) = bits(read(R22));
    assert_eq!(len, 63);
    assert_eq!(set.last(), Some(&62));
    let (len, set) = bits(read(R23));
    assert_eq!((len, set.last()), (63, Some(&62)));
    let (len, set) = bits(read(R24));
    assert_eq!(len, 65);
    assert!(set.contains(&63) && set.contains(&64));
}

#[test]
fn an_identity_refuses_a_database_or_device_of_another_claim() {
    let identity = DeviceIdentity::new(1, 0)
        .unwrap()
        .with_protocol_revision(R24);
    let other = ObjectDatabase::new();
    let refused = revision_error(identity.validate_database(&other));
    assert_eq!(
        refused,
        RevisionError::Database {
            database: R22,
            claimed: R24,
        }
    );
    // The text names each party by what it is.
    assert_eq!(
        refused.to_string(),
        "the object database claims protocol revision 22 where the device identity claims 24"
    );
    let device = DeviceObject::new(DeviceConfig {
        identity: DeviceIdentity::new(1, 0).unwrap(),
        ..DeviceConfig::default()
    })
    .unwrap();
    assert_eq!(
        revision_error(identity.validate_device(&device)),
        RevisionError::Mismatch {
            device: 22,
            claimed: R24,
        }
    );
}

/// The adapter hook can put any object in a slot, so what it leaves is
/// held to the claim: a trimmed output swapped in below 24 is reported, and
/// one that fits is not.
#[test]
fn an_adapter_that_leaves_newer_rows_is_refused() {
    let plain = || Box::new(LightingOutputObject::new(1, "LO-trim").unwrap());
    let oid = plain().object_identifier();
    for claimed in [R22, R23] {
        let mut db = ObjectDatabase::with_protocol_revision(claimed);
        db.add(plain()).unwrap();
        let refused = db
            .with_object_adapter(&oid, |slot| *slot = Box::new(trimmed_output()))
            .map(|_| ());
        assert_eq!(
            revision_error(refused),
            RevisionError::Property {
                object_type: ObjectType::LIGHTING_OUTPUT,
                property: PropertyIdentifier::HIGH_END_TRIM,
                claimed,
                needs: R24,
            }
        );
        // Put right by the caller: the plain output fits again.
        assert_eq!(
            db.with_object_adapter(&oid, |slot| *slot = plain())
                .unwrap(),
            Some(())
        );
    }
    let mut db = ObjectDatabase::with_protocol_revision(R24);
    db.add(plain()).unwrap();
    db.with_object_adapter(&oid, |slot| *slot = Box::new(trimmed_output()))
        .unwrap();
}
