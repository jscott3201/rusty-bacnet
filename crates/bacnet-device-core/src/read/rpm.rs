//! ReadPropertyMultiple planning and the service ACK, encoded straight into
//! the host's buffer within the request's work and byte limits.
use super::budget::{ReadFailure, Work};
use super::group::{self, GroupMembers};
use super::property;
use super::source::RowSource;
use super::{LiveLists, ReadOverlay, ReadScope};
use alloc::vec::Vec;
use bacnet_encoding::constructed::check_property_value;
use bacnet_encoding::primitives::encode_property_value;
use bacnet_encoding::tags;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::host::DeviceListReads;
use bacnet_objects::property_metadata::check_read_array_index;
use bacnet_objects::traits::BACnetObject;
use bacnet_services::rpm::{ReadAccessResult, ReadPropertyMultipleRequest, ReadResultElement};
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier};
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::BytesMut;

/// One specification after target resolution and ALL/REQUIRED/OPTIONAL
/// expansion; a Group's Present_Value plans its members the same way.
pub(crate) struct PlannedObject {
    pub(crate) lookup_oid: ObjectIdentifier,
    pub(crate) properties: Vec<PlannedRow>,
}

/// One expanded result row and where its value comes from. A row that
/// reads a Group's whole Present_Value carries the Group's members, planned
/// and charged with the row.
pub(crate) struct PlannedRow {
    pub(crate) reference: PropertyReference,
    pub(crate) source: RowSource,
}

/// Visit the properties `reference` expands to on `object`, in order: ALL,
/// REQUIRED and OPTIONAL expand, any other property is itself. `visit`'s
/// error stops the expansion.
// Visit expansion rows without collecting a second, unbounded expansion vector.
// Opaque metadata allocation is outside this service budget.
pub(crate) fn expand(
    object: &dyn BACnetObject,
    reference: &PropertyReference,
    mut visit: impl FnMut(PropertyIdentifier) -> Result<(), ReadFailure>,
) -> Result<(), ReadFailure> {
    let id = reference.property_identifier;
    if !matches!(
        id,
        PropertyIdentifier::ALL | PropertyIdentifier::REQUIRED | PropertyIdentifier::OPTIONAL
    ) {
        return visit(id);
    }
    expand_special(object, id, &mut visit)
}

/// [`expand`] for ALL, REQUIRED and OPTIONAL (`id` is one of them).
///
/// Out of line, and one copy for every caller: inlined into the planner,
/// the test of a row's presence condition is part of the planner's code,
/// and a condition added to the list then moved the cost of a request that
/// names its properties and never comes here (#2852: two conditions,
/// +23 instructions for each ReadPropertyMultiple of ten named
/// properties, all in `plan_specs`'s own count).
#[inline(never)]
fn expand_special(
    object: &dyn BACnetObject,
    id: PropertyIdentifier,
    visit: &mut dyn FnMut(PropertyIdentifier) -> Result<(), ReadFailure>,
) -> Result<(), ReadFailure> {
    for row in object.property_metadata().iter() {
        let selected = match id {
            PropertyIdentifier::ALL => row.property_identifier != PropertyIdentifier::PROPERTY_LIST,
            PropertyIdentifier::REQUIRED => {
                row.property_identifier != PropertyIdentifier::PROPERTY_LIST && row.is_required()
            }
            _ => !row.is_required(),
        };
        if selected {
            visit(row.property_identifier)?;
        }
    }
    Ok(())
}

/// Every planned row of `objects`, with the object it reads.
pub(crate) fn planned_rows(
    objects: &[PlannedObject],
) -> impl Iterator<Item = (ObjectIdentifier, &PlannedRow)> {
    objects.iter().flat_map(|object| {
        object
            .properties
            .iter()
            .map(move |row| (object.lookup_oid, row))
    })
}

/// The [local Device](ObjectDatabase::local_device)'s server-owned lists that
/// planned `rows` read, its COV lists and its Device_Address_Binding (#1369):
/// the identity's Device in a running server, even beside a lower one
/// (#2227). A row naming one on that
/// Device, or such a row among the planned members of a Group whose whole
/// Present_Value is read (#1171). A plan holds exactly the rows the request
/// will read, ALL, REQUIRED and OPTIONAL already expanded, so the request
/// samples only the lists it serves (#1213).
pub(crate) fn live_cov_selection<'a>(
    db: &ObjectDatabase,
    rows: impl IntoIterator<Item = (ObjectIdentifier, &'a PlannedRow)>,
) -> Option<LiveLists> {
    // Only a plan that names one of the lists pays the Device lookup.
    let mut device = None;
    let mut selection: Option<LiveLists> = None;
    let mut select = |oid: ObjectIdentifier, row: &PlannedRow| {
        let (active, multiple, address_bindings) = match row.reference.property_identifier {
            PropertyIdentifier::ACTIVE_COV_SUBSCRIPTIONS => (true, false, false),
            PropertyIdentifier::ACTIVE_COV_MULTIPLE_SUBSCRIPTIONS => (false, true, false),
            PropertyIdentifier::DEVICE_ADDRESS_BINDING => (false, false, true),
            _ => return,
        };
        if *device.get_or_insert_with(|| db.local_device().identifier()) != Some(oid) {
            return;
        }
        let selection = selection.get_or_insert(LiveLists {
            device: oid,
            active_cov: false,
            active_cov_multiple: false,
            address_bindings: false,
        });
        selection.active_cov |= active;
        selection.active_cov_multiple |= multiple;
        selection.address_bindings |= address_bindings;
    };
    for (oid, row) in rows {
        select(oid, row);
        for (member, member_row) in row.source.group().into_iter().flat_map(GroupMembers::rows) {
            select(member, member_row);
        }
    }
    selection
}

/// A ReadPropertyMultiple request planned before any value is read: every
/// result row after target resolution and expansion, a Group's member rows
/// included, charged to the request's work limit. Planning reads no value, so
/// the request takes its one COV snapshot from the plan, then reads (#1213).
pub struct RpmPlan(Vec<PlannedObject>);

impl RpmPlan {
    /// Plan `request` within `limit` result rows. A request past it fails
    /// with [`ReadFailure::Work`] here, before any value is read.
    pub fn new<O: ReadOverlay>(
        db: &ObjectDatabase,
        scope: &ReadScope,
        overlay: Option<&O>,
        request: &ReadPropertyMultipleRequest,
        limit: usize,
    ) -> Result<Self, ReadFailure> {
        plan(db, scope, overlay, request, limit).map(Self)
    }

    /// The result rows planned, ALL, REQUIRED and OPTIONAL expanded; a
    /// Group's member rows aren't counted.
    #[cfg(test)]
    pub(crate) fn rows(&self) -> usize {
        planned_rows(&self.0).count()
    }

    /// The local Device's COV lists the planned rows read.
    pub fn live_lists(&self, db: &ObjectDatabase) -> Option<LiveLists> {
        live_cov_selection(db, planned_rows(&self.0))
    }

    /// Read every planned row into `buf`, within `max_service_ack_bytes`.
    ///
    /// Each row is encoded straight into `buf`, its value in place (#2918).
    /// Atomic with respect to the caller's buffer, not object read side
    /// effects: a read past the limit leaves `buf` as it was. Observations
    /// are provisional until this entire call succeeds. The caller must
    /// discard them on failure; callbacks carry the requested index (which
    /// may differ from the response index) and no property values. `overlay`
    /// owns the effective Device definitions and the request-local COV values
    /// for every row.
    pub fn read<O: ReadOverlay>(
        self,
        db: &ObjectDatabase,
        overlay: Option<&O>,
        buf: &mut BytesMut,
        max_service_ack_bytes: usize,
        mut completed: impl FnMut(
            ObjectIdentifier,
            PropertyIdentifier,
            Option<u32>,
            Option<(ErrorClass, ErrorCode)>,
        ),
    ) -> Result<(), ReadFailure> {
        let limit = AckLimit {
            start: buf.len(),
            max: max_service_ack_bytes,
        };
        let read = encode_objects(self.0, db, overlay, buf, &limit, &mut completed);
        if read.is_err() {
            buf.truncate(limit.start);
        }
        read
    }
}

/// Append each object's ReadAccessResult to `buf`, failing as soon as what
/// is written passes `limit`. Each object is looked up once for all its
/// rows, and each row reported to `completed` once it fits.
fn encode_objects<O: ReadOverlay>(
    objects: Vec<PlannedObject>,
    db: &ObjectDatabase,
    overlay: Option<&O>,
    buf: &mut BytesMut,
    limit: &AckLimit,
    completed: &mut impl FnMut(
        ObjectIdentifier,
        PropertyIdentifier,
        Option<u32>,
        Option<(ErrorClass, ErrorCode)>,
    ),
) -> Result<(), ReadFailure> {
    for PlannedObject {
        lookup_oid,
        properties,
    } in objects
    {
        ReadAccessResult::encode_header(buf, &lookup_oid);
        // An early exit only: a limit this fails, the first row's check (or
        // the footer's) fails too, with the same error and no row reported.
        limit.check(buf, FOOTER_LEN)?;
        let stored = property::read_target_object(db, &lookup_oid);
        let served = stored.and_then(|object| overlay.and_then(|overlay| overlay.view(object)));
        let object = served
            .as_ref()
            .map(|served| served as &dyn BACnetObject)
            .or(stored);
        for row in properties {
            let property = row.reference.property_identifier;
            let requested_index = row.reference.property_array_index;
            let error = encode_row(db, overlay, object, row, buf);
            limit.check(buf, FOOTER_LEN)?;
            completed(lookup_oid, property, requested_index, error);
        }
        ReadAccessResult::encode_footer(buf);
        limit.check(buf, 0)?;
    }
    Ok(())
}

/// The octets [`ReadAccessResult::encode_footer`] writes: the closing tag
/// that ends an object's results, which the limit keeps room for while the
/// object's rows are written.
const FOOTER_LEN: usize = 1;

/// The byte limit of an ACK written into a buffer from `start`.
struct AckLimit {
    start: usize,
    max: usize,
}

impl AckLimit {
    /// Fail once the ACK written so far, with `reserved` octets still to
    /// come, would pass the limit.
    fn check(&self, buf: &BytesMut, reserved: usize) -> Result<(), ReadFailure> {
        buf.len()
            .saturating_sub(self.start)
            .checked_add(reserved)
            .filter(|&n| n <= self.max)
            .map(drop)
            .ok_or(ReadFailure::Bytes)
    }
}

fn plan<O: ReadOverlay>(
    db: &ObjectDatabase,
    scope: &ReadScope,
    overlay: Option<&O>,
    request: &ReadPropertyMultipleRequest,
    limit: usize,
) -> Result<Vec<PlannedObject>, ReadFailure> {
    plan_specs(
        db,
        scope,
        overlay,
        &request.list_of_read_access_specs,
        &mut Work::new(limit),
        true,
    )
}

/// Resolve and expand `specs`, charging every row to `work`. With `groups`, a
/// row that reads a Group's whole Present_Value plans the Group's members as
/// well; member rows are planned without it, so they read each object's own
/// value and a Group listed as a member can't make the read recurse.
pub(crate) fn plan_specs<O: ReadOverlay>(
    db: &ObjectDatabase,
    scope: &ReadScope,
    overlay: Option<&O>,
    specs: &[ReadAccessSpecification],
    work: &mut Work,
    groups: bool,
) -> Result<Vec<PlannedObject>, ReadFailure> {
    let mut plan = Vec::new();
    for spec in specs {
        let lookup_oid = property::resolve_target(db, scope, &spec.object_identifier);
        let stored = property::read_target_object(db, &lookup_oid);
        let served = stored.and_then(|object| overlay.and_then(|overlay| overlay.view(object)));
        let object = served
            .as_ref()
            .map(|served| served as &dyn BACnetObject)
            .or(stored);
        let mut properties = Vec::new();
        for reference in &spec.list_of_property_references {
            let mut push = |id| {
                work.charge()?;
                let row = PropertyReference {
                    property_identifier: id,
                    property_array_index: if id == reference.property_identifier {
                        reference.property_array_index
                    } else {
                        None
                    },
                };
                let source = match object {
                    Some(object) if groups => {
                        group::plan_source(db, scope, overlay, object, &row, work)?
                    }
                    // A Group's member rows expand no Group, but read a
                    // property the database keeps from it.
                    Some(object) => RowSource::kept(db, object, id),
                    None => RowSource::Object,
                };
                properties.push(PlannedRow {
                    reference: row,
                    source,
                });
                Ok(())
            };
            match object {
                Some(object) => expand(object, reference, push)?,
                None => push(reference.property_identifier)?,
            }
        }
        // Empty object wrappers are retained; their count is bounded by the
        // existing decoded request, not by the expanded-result policy.
        plan.push(PlannedObject {
            lookup_oid,
            properties,
        });
    }
    Ok(plan)
}

/// Append one planned row's result to `buf`: what precedes its value, then
/// the value encoded in place or the row's error, which this returns.
/// `object` is the effective read view of the row's target, if it exists.
/// Lookup and canonical array-index precedence match ReadProperty; the
/// row's value comes from where its plan chose ([`RowSource`]).
pub(crate) fn encode_row<O: ReadOverlay>(
    db: &ObjectDatabase,
    overlay: Option<&O>,
    object: Option<&dyn BACnetObject>,
    row: PlannedRow,
    buf: &mut BytesMut,
) -> Option<(ErrorClass, ErrorCode)> {
    let PlannedRow { reference, source } = row;
    let id = reference.property_identifier;
    let index = reference.property_array_index;
    let response_index = property::rpm_response_index(object, id, index);
    ReadResultElement::encode_reference(buf, id, response_index);
    let error = match object {
        None => Some((ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT)),
        Some(object) => {
            let value = check_read_array_index(object, id, index).and_then(|()| match source {
                RowSource::Object => object.read_property(id, index),
                RowSource::Group(members) => group::value(db, overlay, members),
                RowSource::Database => db.read_device_property(id, index),
            });
            match value {
                Ok(value) => encode_value(buf, id, &value).err(),
                Err(Error::Remote(RemoteError::Error { class, code })) => Some((class, code)),
                Err(_) => Some((ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY)),
            }
        }
    };
    if let Some((class, code)) = error {
        ReadResultElement::encode_error(buf, class, code);
    }
    error
}

/// Append `value`, read for `property`, between a result's `[4]` opening
/// and closing tags, encoded in place. A value the encoder fails on, or one
/// the ACK encoder would refuse, is the row's error instead, and `buf` is
/// left as it was.
fn encode_value(
    buf: &mut BytesMut,
    property: PropertyIdentifier,
    value: &PropertyValue,
) -> Result<(), (ErrorClass, ErrorCode)> {
    let start = buf.len();
    tags::encode_opening_tag(buf, 4);
    let value_at = buf.len();
    // One property may return/encode an arbitrarily large owned value. Only
    // accumulated service bytes are bounded here.
    let refused = match encode_property_value(buf, value) {
        Err(_) => Some((ErrorClass::PROPERTY, ErrorCode::OTHER)),
        // A value the RPM-ACK encoder refuses, a legacy-form Event_Parameters
        // value that wouldn't decode back (#2376), is this row's error, as
        // ReadProperty's Error PDU would be, and the other rows are still
        // answered. The check runs once, here: the row is never handed to
        // `ReadResultElement::encode`, which would run it again.
        Ok(()) if check_property_value(property, &buf[value_at..], 4).is_err() => {
            Some((ErrorClass::SERVICES, ErrorCode::OTHER))
        }
        Ok(()) => None,
    };
    if let Some(error) = refused {
        buf.truncate(start);
        return Err(error);
    }
    tags::encode_closing_tag(buf, 4);
    Ok(())
}

#[cfg(test)]
#[path = "rpm_tests.rs"]
mod tests;
