use super::*;
use crate::read::NoOverlay;
use bacnet_objects::analog::AnalogInputObject;
use bacnet_types::constructed::ReadAccessSpecification;
use bacnet_types::enums::{EngineeringUnits, ObjectType};
use core::cell::Cell;

fn reference(property_identifier: PropertyIdentifier) -> PropertyReference {
    PropertyReference {
        property_identifier,
        property_array_index: None,
    }
}

/// ALL, REQUIRED and OPTIONAL visit the metadata rows in order, and the
/// visitor's error stops the expansion where it is.
#[test]
fn expand_follows_the_metadata_and_stops_at_the_visitors_error() {
    let object = AnalogInputObject::new(1, "AI-1", EngineeringUnits::NO_UNITS).unwrap();
    let rows = object.property_metadata();
    let optional: Vec<_> = rows
        .iter()
        .filter(|row| !row.is_required())
        .map(|row| row.property_identifier)
        .collect();
    assert!(optional.len() > 3, "{optional:?}");
    let mut visits = Vec::new();
    let result = expand(&object, &reference(PropertyIdentifier::OPTIONAL), |id| {
        visits.push(id);
        if visits.len() == 3 {
            Err(ReadFailure::Work)
        } else {
            Ok(())
        }
    });
    assert!(matches!(result, Err(ReadFailure::Work)));
    assert_eq!(visits, optional[..3]);

    let mut all = Vec::new();
    expand(&object, &reference(PropertyIdentifier::ALL), |id| {
        all.push(id);
        Ok(())
    })
    .unwrap();
    assert!(!all.contains(&PropertyIdentifier::PROPERTY_LIST));
    assert_eq!(all.len(), rows.len() - 1);
    let mut one = Vec::new();
    expand(
        &object,
        &reference(PropertyIdentifier::PRESENT_VALUE),
        |id| {
            one.push(id);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(one, [PropertyIdentifier::PRESENT_VALUE]);
}

/// For every catalogue type, REQUIRED is the rows' required properties
/// and ALL the rows, each without Property_List, and OPTIONAL the rest
/// of the rows (#2197).
#[test]
fn every_catalogue_type_expands_from_its_rows() {
    use bacnet_objects::property_metadata::required_properties;
    let expanded = |object: &dyn BACnetObject, id| {
        let mut properties = Vec::new();
        expand(object, &reference(id), |property| {
            properties.push(property);
            Ok(())
        })
        .unwrap();
        properties
    };
    let objects = bacnet_objects::catalogue::representatives();
    // bacnet-objects checks the catalogue holds one object per supported type.
    assert!(!objects.is_empty());
    for object in &objects {
        let object = object.as_ref();
        let object_type = object.object_identifier().object_type();
        let rows = object.property_metadata();
        let required: Vec<_> = required_properties(&rows)
            .filter(|&p| p != PropertyIdentifier::PROPERTY_LIST)
            .collect();
        assert_eq!(
            expanded(object, PropertyIdentifier::REQUIRED),
            required,
            "{object_type:?} REQUIRED"
        );
        let all: Vec<_> = rows
            .iter()
            .map(|row| row.property_identifier)
            .filter(|&p| p != PropertyIdentifier::PROPERTY_LIST)
            .collect();
        assert_eq!(
            expanded(object, PropertyIdentifier::ALL),
            all,
            "{object_type:?} ALL"
        );
        let optional: Vec<_> = all
            .iter()
            .copied()
            .filter(|p| !required.contains(p))
            .collect();
        assert_eq!(
            expanded(object, PropertyIdentifier::OPTIONAL),
            optional,
            "{object_type:?} OPTIONAL"
        );
    }
}

/// A plan counts the expanded rows, and fits a limit of exactly that.
#[test]
fn a_plan_counts_its_expanded_rows_against_the_limit() {
    let object = AnalogInputObject::new(1, "AI-1", EngineeringUnits::NO_UNITS).unwrap();
    let expanded = object.property_metadata().len() - 1;
    let mut db = ObjectDatabase::new();
    let oid = object.object_identifier();
    db.add(Box::new(object)).unwrap();
    let request = ReadPropertyMultipleRequest {
        list_of_read_access_specs: vec![ReadAccessSpecification {
            object_identifier: oid,
            list_of_property_references: vec![
                reference(PropertyIdentifier::ALL),
                reference(PropertyIdentifier::PRESENT_VALUE),
            ],
        }],
    };
    let scope = ReadScope::UNLIMITED;
    let plan = RpmPlan::new(&db, &scope, None::<&NoOverlay>, &request, expanded + 1).unwrap();
    assert_eq!(plan.rows(), expanded + 1);
    assert!(matches!(
        RpmPlan::new(&db, &scope, None::<&NoOverlay>, &request, expanded),
        Err(ReadFailure::Work)
    ));
}

/// [`FOOTER_LEN`] is what the footer encoder writes.
#[test]
fn the_footer_is_one_octet() {
    let mut footer = BytesMut::new();
    ReadAccessResult::encode_footer(&mut footer);
    assert_eq!(footer.len(), FOOTER_LEN);
}

/// The limit counts what is written from its start, keeps room for the
/// octets still to come, and refuses a sum that would overflow.
#[test]
fn the_ack_limit_counts_from_its_start() {
    let limit = AckLimit { start: 6, max: 4 };
    let mut buf = BytesMut::from(&b"prefix"[..]);
    limit.check(&buf, 4).unwrap();
    buf.extend_from_slice(&[1, 2]);
    limit.check(&buf, 2).unwrap();
    assert!(matches!(limit.check(&buf, 3), Err(ReadFailure::Bytes)));
    assert!(matches!(
        limit.check(&buf, usize::MAX),
        Err(ReadFailure::Bytes)
    ));
    buf.extend_from_slice(&[3, 4]);
    limit.check(&buf, 0).unwrap();
    buf.extend_from_slice(&[5]);
    assert!(matches!(limit.check(&buf, 0), Err(ReadFailure::Bytes)));
}

/// An overlay that serves every object as it is, counting the objects it
/// is asked to serve: one per lookup of a stored object.
#[derive(Default)]
struct CountingOverlay {
    views: Cell<usize>,
}

impl ReadOverlay for CountingOverlay {
    type View<'a> = <NoOverlay as ReadOverlay>::View<'a>;

    fn view<'a>(&'a self, _: &'a dyn BACnetObject) -> Option<Self::View<'a>> {
        self.views.set(self.views.get() + 1);
        None
    }
}

fn input(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap()
}

/// Two Analog Inputs, and a request for several rows of each and of a
/// missing third.
fn several_rows() -> (ObjectDatabase, ReadPropertyMultipleRequest) {
    let mut db = ObjectDatabase::new();
    for instance in [1, 2] {
        let name = alloc::format!("AI-{instance}");
        let object = AnalogInputObject::new(instance, name, EngineeringUnits::NO_UNITS).unwrap();
        db.add(Box::new(object)).unwrap();
    }
    let spec = |instance, properties: &[PropertyIdentifier]| ReadAccessSpecification {
        object_identifier: input(instance),
        list_of_property_references: properties.iter().copied().map(reference).collect(),
    };
    let request = ReadPropertyMultipleRequest {
        list_of_read_access_specs: vec![
            spec(
                1,
                &[
                    PropertyIdentifier::PRESENT_VALUE,
                    PropertyIdentifier::OBJECT_NAME,
                    PropertyIdentifier::UNITS,
                ],
            ),
            spec(
                99,
                &[
                    PropertyIdentifier::PRESENT_VALUE,
                    PropertyIdentifier::OBJECT_NAME,
                ],
            ),
            spec(2, &[PropertyIdentifier::ALL]),
        ],
    };
    (db, request)
}

/// Reading a plan looks each object up once for all its rows, not once per
/// row (#2918): the overlay serves each stored object once.
#[test]
fn each_object_is_looked_up_once_for_all_its_rows() {
    let (db, request) = several_rows();
    let overlay = CountingOverlay::default();
    let scope = ReadScope::UNLIMITED;
    let plan = RpmPlan::new(&db, &scope, Some(&overlay), &request, usize::MAX).unwrap();
    assert!(plan.rows() > 6, "ALL expands to more than one row");
    overlay.views.set(0);
    let mut rows = 0;
    let mut buf = BytesMut::new();
    plan.read(&db, Some(&overlay), &mut buf, usize::MAX, |_, _, _, _| {
        rows += 1;
    })
    .unwrap();
    assert!(rows > 6, "{rows}");
    // Two stored objects; the missing one has nothing to serve.
    assert_eq!(overlay.views.get(), 2);
}

/// A read appends its ACK after what the buffer holds. Past the byte limit
/// it fails and leaves the buffer as it was; at the ACK's length it fits.
#[test]
fn a_read_past_the_limit_leaves_the_buffer_as_it_was() {
    let (db, request) = several_rows();
    let read = |limit| {
        let plan = RpmPlan::new(
            &db,
            &ReadScope::UNLIMITED,
            None::<&NoOverlay>,
            &request,
            100,
        )
        .unwrap();
        let mut buf = BytesMut::from(&b"prefix"[..]);
        let result = plan.read(&db, None::<&NoOverlay>, &mut buf, limit, |_, _, _, _| {});
        (result, buf)
    };
    let (result, full) = read(usize::MAX);
    result.unwrap();
    assert!(full.starts_with(b"prefix"));
    let ack = full.len() - b"prefix".len();
    let (result, buf) = read(ack);
    result.unwrap();
    assert_eq!(buf, full);
    let (result, buf) = read(ack - 1);
    assert!(matches!(result, Err(ReadFailure::Bytes)), "{result:?}");
    assert_eq!(&buf[..], b"prefix");
}
