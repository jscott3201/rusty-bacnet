//! A Group object's Present_Value, rebuilt from its members on every read
//! (Clause 12.14.6).
//!
//! A Group stores no Present_Value: the object can't reach its members, so
//! the read services build the list here, under the database guard the
//! request already holds.
//!
//! Work policy (#1172): a Group may list any number of members, and the
//! request that reads its Present_Value pays for them. Each member row, after
//! ALL, REQUIRED and OPTIONAL expand, counts against the same work limit as
//! the request's own rows (`ReadPropertyMultipleBudget::max_result_elements`).
//! Several Groups in one ReadPropertyMultiple share that one limit, and a
//! request that would pass it is aborted with OUT_OF_RESOURCES before any
//! member is read, the answer ReadPropertyMultiple gives any request over its
//! work limit. ReadProperty and ReadRange have no work limit of their own, so
//! they get the limit of a ReadPropertyMultiple that names only this
//! Present_Value: the row itself plus the member rows. On the shared
//! endpoint, which has no ReadPropertyMultiple budget, ReadProperty uses the
//! session's configured read work limit (#1215). The low-level helpers with
//! no executor view have no limit.
//!
//! A member may name the Device's COV subscription lists. Every read service
//! plans its rows, a Group's member rows included, before it reads a value,
//! and samples the live lists once for the request when the plan reads one,
//! so those member rows serve the request's one live snapshot (#1171, #1213).
use super::budget::{ReadFailure, Work};
use super::property;
use super::rpm::{self, PlannedObject, PlannedRow};
use super::source::RowSource;
use super::{ReadOverlay, ReadScope};
use alloc::vec::Vec;
use bacnet_encoding::constructed::decode_read_access_specification;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::host::DeviceListReads;
use bacnet_objects::traits::BACnetObject;
use bacnet_services::rpm::ReadAccessResult;
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::BytesMut;

/// A Group's members, planned for the request that reads its Present_Value.
/// A list that doesn't decode keeps its error for the row to report.
pub struct GroupMembers(Result<Vec<PlannedObject>, Error>);

impl GroupMembers {
    /// Every planned member row, with the member object it reads; none when
    /// the list didn't decode.
    pub(crate) fn rows(&self) -> impl Iterator<Item = (ObjectIdentifier, &PlannedRow)> {
        self.0.as_deref().into_iter().flat_map(rpm::planned_rows)
    }
}

/// Plan a single-property read (ReadProperty, ReadRange, the local read) of
/// a found object: the read's own row and, for a Group's whole
/// Present_Value, the member rows, all charged to the scope's work limit.
///
/// Hosts plan through [`PropertyPlan::new`](super::PropertyPlan::new).
pub(crate) fn plan_property<O: ReadOverlay>(
    db: &ObjectDatabase,
    scope: &ReadScope,
    overlay: Option<&O>,
    object: &dyn BACnetObject,
    reference: &PropertyReference,
) -> Result<RowSource, ReadFailure> {
    let mut work = Work::new(scope.work_limit);
    // This read's own row, as a one-property ReadPropertyMultiple counts it.
    work.charge()?;
    plan_source(db, scope, overlay, object, reference, &mut work)
}

/// Read `property` of a found object the way the read services serve it,
/// from the `source` its plan chose: a Group's whole Present_Value is
/// rebuilt from its members, the local Device's Object_List and
/// Database_Revision come from the database, and every other read is the
/// object's own answer (the host's, when `object` is a served view).
#[inline]
pub fn read_served_property<O: ReadOverlay>(
    db: &ObjectDatabase,
    overlay: Option<&O>,
    object: &dyn BACnetObject,
    property: PropertyIdentifier,
    array_index: Option<u32>,
    source: RowSource,
) -> Result<PropertyValue, Error> {
    match source {
        RowSource::Object => object.read_property(property, array_index),
        RowSource::Group(members) => value(db, overlay, members),
        RowSource::Database => db.read_device_property(property, array_index),
    }
}

/// Where the row `reference` of `object` takes its value from: a Group's
/// members, when it reads the whole Present_Value of a Group, each planned
/// as ReadPropertyMultiple plans one specification with every member row
/// charged to `work`; the database, for a property it keeps
/// ([`RowSource::kept`]); the object itself for any other row.
pub(crate) fn plan_source<O: ReadOverlay>(
    db: &ObjectDatabase,
    scope: &ReadScope,
    overlay: Option<&O>,
    object: &dyn BACnetObject,
    reference: &PropertyReference,
    work: &mut Work,
) -> Result<RowSource, ReadFailure> {
    if reference.property_identifier != PropertyIdentifier::PRESENT_VALUE {
        return Ok(RowSource::kept(db, object, reference.property_identifier));
    }
    if reference.property_array_index.is_some()
        || object.object_identifier().object_type() != ObjectType::GROUP
    {
        return Ok(RowSource::Object);
    }
    let planned = match members(object) {
        Ok(specs) => Ok(rpm::plan_specs(db, scope, overlay, &specs, work, false)?),
        Err(error) => Err(error),
    };
    Ok(RowSource::Group(GroupMembers(planned)))
}

/// One ReadAccessResult per member, in List_Of_Group_Members order.
///
/// Each member is read as ReadPropertyMultiple reads one specification:
/// ALL, REQUIRED and OPTIONAL expand against the member, a member naming no
/// object in this device gets OBJECT / UNKNOWN_OBJECT for each reference,
/// and a property that fails to read carries its error in place of a value.
/// Member rows were planned without Group expansion, so they use each
/// object's own reader and a Group listed as a member can't make this read
/// recurse.
pub(crate) fn value<O: ReadOverlay>(
    db: &ObjectDatabase,
    overlay: Option<&O>,
    members: GroupMembers,
) -> Result<PropertyValue, Error> {
    let results = members
        .0?
        .into_iter()
        .map(|member| {
            let stored = property::read_target_object(db, &member.lookup_oid);
            let served = stored.and_then(|object| overlay.and_then(|overlay| overlay.view(object)));
            let object = served
                .as_ref()
                .map(|served| served as &dyn BACnetObject)
                .or(stored);
            // Each member's ReadAccessResult, its rows encoded in place as a
            // ReadPropertyMultiple's are.
            let mut encoded = BytesMut::new();
            ReadAccessResult::encode_header(&mut encoded, &member.lookup_oid);
            for row in member.properties {
                rpm::encode_row(db, overlay, object, row, &mut encoded);
            }
            ReadAccessResult::encode_footer(&mut encoded);
            PropertyValue::ApplicationData(Vec::from(encoded))
        })
        .collect();
    Ok(PropertyValue::List(results))
}

/// The group's members, decoded from its List_Of_Group_Members elements.
/// A built-in Group always serves decodable ones; a custom object whose
/// list doesn't decode fails the read with PROPERTY / OTHER.
pub(crate) fn members(group: &dyn BACnetObject) -> Result<Vec<ReadAccessSpecification>, Error> {
    let PropertyValue::List(elements) =
        group.read_property(PropertyIdentifier::LIST_OF_GROUP_MEMBERS, None)?
    else {
        return Err(other());
    };
    elements
        .iter()
        .map(|element| match element {
            PropertyValue::ApplicationData(bytes) => {
                match decode_read_access_specification(bytes, 0) {
                    Ok((member, end)) if end == bytes.len() => Ok(member),
                    _ => Err(other()),
                }
            }
            _ => Err(other()),
        })
        .collect()
}

fn other() -> Error {
    Error::protocol(ErrorClass::PROPERTY, ErrorCode::OTHER)
}
