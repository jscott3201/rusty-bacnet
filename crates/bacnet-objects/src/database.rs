//! ObjectDatabase — stores and retrieves BACnet objects by identifier.

use crate::collections::{HashMap, HashSet};
use crate::prelude::*;
use alloc::sync::Arc;

use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::protocol_revision::ProtocolRevision;

use crate::clock::{ClockFrame, ClockReader};
use crate::event_enrollment::EventEnrollmentMonitoredSource;
use crate::traits::{BACnetObject, Clocks, DeadlineWaker, MonotonicClock, Retirement};

mod adapter;
mod averaging_sampling;
mod event_algorithm_inhibit;
mod event_log;
mod input_references;
mod local_device;
mod membership;
mod network_port;
mod object_list;
mod revision;
mod sc_port;
mod sc_port_changes;
mod store;
#[doc(hidden)]
pub use revision::ServingInternal;
#[doc(hidden)]
pub use sc_port::ScCertificatePems;
mod trend_poll;
pub use adapter::{AdapterRefused, check_claim};
pub use local_device::LocalDevice;
#[doc(hidden)]
pub use membership::{MembershipWaker, MembershipWork};
pub use store::EventWalk;
use store::ObjectStore;
use trend_poll::TrendPollSchedule;

/// A collection of BACnet objects, keyed by ObjectIdentifier.
///
/// Enforces Object_Name uniqueness within a device.
/// Maintains secondary indexes for O(1) name lookup and O(1) type lookup.
pub struct ObjectDatabase {
    audit_owner: Option<alloc::sync::Weak<AuditOwnership>>,
    /// The Device a running server or endpoint speaks for, set from its
    /// frozen identity (#2227). `None` falls back to the lowest Device.
    bound_device: Option<ObjectIdentifier>,
    /// Shared with each [`ServingInternal`] a server or endpoint holds
    /// while it serves this database (#2846).
    serving: Arc<()>,
    network_port: Option<network_port::NetworkPortRegistration>,
    /// The objects, with the event summary services' index of them
    /// (#2920). Every mutable borrow of an object goes through it.
    objects: ObjectStore,
    trend_poll: TrendPollSchedule,
    /// The clocks every object is bound to: the shared Device clock reader
    /// (`None` is an explicit clockless database), the monotonic source and
    /// the deadline waker (#1384).
    clocks: Clocks,
    /// Device-local EventNotification ordering source for clockless operation.
    event_sequence: Arc<EventSequence>,
    /// Reverse index: object name → ObjectIdentifier for uniqueness enforcement.
    name_index: HashMap<String, ObjectIdentifier>,
    /// Type index: object type → set of ObjectIdentifiers for fast enumeration.
    type_index: HashMap<ObjectType, Vec<ObjectIdentifier>>,
    /// Every object but the Devices, in the order added: Object_List after
    /// the Devices, which the local Device serves (#2669; `object_list`).
    order: Vec<ObjectIdentifier>,
    /// Database_Revision, which moves with each add and remove (#2669).
    revision: u32,
    /// Event Enrollment objects whose private evaluator state must be reset
    /// before it can be used again.
    invalid_enrollment_eval_state: HashSet<ObjectIdentifier>,
    /// Source ownership for custom Event Enrollment objects that implement
    /// evaluation state but not the optional object-owned source channel.
    enrollment_eval_sources: HashMap<ObjectIdentifier, EventEnrollmentMonitoredSource>,
    /// What adding and removing objects left for the server (#1341, #1440).
    membership: membership::MembershipQueue,
    /// The Protocol_Revision the device claims (#2846): no object newer
    /// than it gets in.
    protocol_revision: ProtocolRevision,
}

/// A non-consuming reservation of the database-local event sequence source.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventSequenceReservation {
    number: u16,
}

impl EventSequenceReservation {
    /// The sequence number selected by this reservation.
    #[doc(hidden)]
    pub fn number(self) -> u16 {
        self.number
    }
}

mod audit_ownership;
mod event_sequence;
pub use audit_ownership::AuditOwnership;
pub use event_sequence::EventSequence;

impl Default for ObjectDatabase {
    fn default() -> Self {
        Self::new()
    }
}

impl ObjectDatabase {
    /// Create an empty database, which claims the default
    /// Protocol_Revision, 22
    /// ([`with_protocol_revision`](Self::with_protocol_revision) for another).
    pub fn new() -> Self {
        Self::with_protocol_revision(ProtocolRevision::DEFAULT)
    }

    /// Create an empty database that claims `revision` (#2846), which
    /// decides what [`add`](Self::add) takes: the claim of the identity its
    /// Device is built from, when it is to hold one.
    pub fn with_protocol_revision(revision: ProtocolRevision) -> Self {
        Self {
            protocol_revision: revision,
            objects: ObjectStore::default(),
            trend_poll: TrendPollSchedule::default(),
            clocks: Clocks::default(),
            event_sequence: Arc::default(),
            audit_owner: None,
            bound_device: None,
            serving: Arc::new(()),
            network_port: None,
            name_index: HashMap::new(),
            type_index: HashMap::new(),
            order: Vec::new(),
            revision: 0,
            invalid_enrollment_eval_state: HashSet::new(),
            enrollment_eval_sources: HashMap::new(),
            membership: membership::MembershipQueue::default(),
        }
    }

    /// Add an object to the database.
    ///
    /// Returns [`Error::Range`] if the object's instance number is the
    /// reserved 4194303 (Clause 12.1.1), which no object may hold.
    ///
    /// Returns [`Error::Revision`] for an object newer than the
    /// Protocol_Revision the database [claims](Self::protocol_revision)
    /// (#2846): one of a type, or holding a property, that a later revision
    /// introduced, such as a Color object or a Lighting Output with a trim
    /// under a claim below 24. The error names the revision to claim. A
    /// [`DeviceObject`](crate::device::DeviceObject) must have been built
    /// for the database's claim, and is refused otherwise. The object is
    /// judged as it stands, and asked whether it takes the claim
    /// ([`BACnetObject::check_claim`]), then told it
    /// ([`BACnetObject::tell_claim`]). Only an object that goes back on its
    /// answer refuses there, past [`check_addable`](Self::check_addable),
    /// and is dropped like any object `add` refuses.
    ///
    /// Returns PROPERTY / DUPLICATE_NAME if another object already has the
    /// same `object_name()`, as
    /// [`check_name_available`](Self::check_name_available) does.
    /// Replacing an object with the same OID is allowed unless an installed
    /// Audit runtime protects its membership. Protection is checked before any binding.
    ///
    /// Once the object is in, every Pulse Converter whose Input_Reference
    /// names it, or the object itself when it is one, has the reference
    /// judged again (`ObjectDatabase::check_input_reference`); one whose
    /// Reliability changes is queued for the server's COV fanout. A Schedule
    /// holding a refused reference to it is queued for the server to retry
    /// that reference (#1440). A Schedule replaced gives up the slots it
    /// held, as [`remove`](Self::remove) has it do (#2264). A timed object
    /// replaced retires as [`Retirement::Released`] (#2479): it ends what it
    /// runs but leaves its storage as it was, since the object put in its
    /// place may restore from the same storage. So a Load Control replaced
    /// by one over other storage leaves its request stored, to come back
    /// with a later object built over that storage; to end and forget it,
    /// [`remove`](Self::remove) the object first, then add the new one. The
    /// replaced object is dropped here, under the caller's borrow, and
    /// dropping an object with storage waits for the saves it queued
    /// earlier (see [`crate::durable`]).
    ///
    /// An object added under a new identifier joins the local Device's
    /// Object_List and moves Database_Revision
    /// ([`object_list`](Self::object_list), #2669); a replaced one keeps its
    /// place and leaves the revision alone.
    ///
    /// No object moves the claim, in any order of adding;
    /// [`protocol_revision`](Self::protocol_revision) says where it is set.
    pub fn add(&mut self, mut object: Box<dyn BACnetObject>) -> Result<(), Error> {
        // Nothing newer than the claimed revision comes in (#2846).
        self.check_addable(object.as_ref())?;
        self.tell_claim(object.as_mut())?;
        if let Some(timed) = object.timed() {
            timed.bind_clocks(&self.clocks);
        }
        let oid = object.object_identifier();
        let name = object.object_name().to_string();

        // If replacing an existing object, remove its old name from the index
        // and invalidate state owned by enrollments that monitor it.
        let mut renamed = false;
        if let Some(old) = self.objects.get(&oid) {
            if let Some(reporter) = old.audit_reporter() {
                reporter.status_internal().configuration_changed();
            }
            let old_name = old.object_name().to_string();
            renamed = old_name != name;
            self.name_index.remove(&old_name);
            self.invalidate_enrollments_monitoring(&oid);
        }

        self.name_index.insert(name, oid);
        let is_new = !self.objects.contains_key(&oid);
        self.enrollment_eval_sources.remove(&oid);
        self.trend_poll.retire(&oid);
        // A Schedule or Staging object replaced gives up the slots it held,
        // as a removed one does (#2264, #2265), and a timed one retires
        // with its storage left alone (#2479); the new object starts from
        // what it holds.
        if let Some(mut replaced) = self.objects.insert(oid, object) {
            retire(replaced.as_mut(), Retirement::Released);
            self.commander_removed(oid, replaced.as_mut());
        }
        self.audit_membership_changed(oid, true);
        if is_new {
            self.type_index
                .entry(oid.object_type())
                .or_default()
                .push(oid);
            self.list_added(oid);
        } else if renamed {
            self.list_renamed(&oid);
        }
        self.membership_changed(oid, true);
        self.sc_port_membership_changed(oid);
        Ok(())
    }

    /// Whether [`add`](Self::add) would take `object`: every refusal it
    /// gives, given without taking the object, which `add` makes first
    /// itself. A caller holding objects it can't rebuild checks here before
    /// it hands one over (#2752).
    pub fn check_addable(&self, object: &(dyn BACnetObject + 'static)) -> Result<(), Error> {
        self.check_addable_over(object, false)
    }

    /// [`check_addable`](Self::check_addable), for `object` going in where
    /// a certificate File is taken out first when `over_certificate_file`,
    /// as a publication of BACnet/SC ports does: that File's hold while the
    /// database is served doesn't stand in its way.
    fn check_addable_over(
        &self,
        object: &(dyn BACnetObject + 'static),
        over_certificate_file: bool,
    ) -> Result<(), Error> {
        let identifier = object.object_identifier();
        ObjectIdentifier::new_addressable(identifier.object_type(), identifier.instance_number())?;
        self.check_network_port_membership(&identifier)?;
        if !over_certificate_file {
            self.check_certificate_file_membership(&identifier)?;
        }
        self.check_audit_membership(&identifier, true)?;
        // A name in use by a *different* object.
        self.check_name_available(&identifier, object.object_name())?;
        self.check_claim(object)
    }

    /// Look up an object by its name. O(1) via the name index.
    pub fn find_by_name(&self, name: &str) -> Option<&dyn BACnetObject> {
        let oid = self.name_index.get(name)?;
        self.objects.get(oid).map(|object| object as _)
    }

    /// Check whether `new_name` is available for object `oid`.
    ///
    /// Returns `Ok(())` if the name is unused or already belongs to `oid`,
    /// and PROPERTY / DUPLICATE_NAME if another object owns it. Clause 18.3
    /// lists that code under the PROPERTY class, and the WriteProperty and
    /// WritePropertyMultiple error tables (15.9.1.3.1, 15.10.1.3.1) give the
    /// same pair; CreateObject's table (15.3.1.3.1) has no row for a name in
    /// use, so its initial values answer as WriteProperty does.
    pub fn check_name_available(
        &self,
        oid: &ObjectIdentifier,
        new_name: &str,
    ) -> Result<(), Error> {
        if let Some(&owner) = self.name_index.get(new_name)
            && owner != *oid
        {
            return Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::DUPLICATE_NAME,
            ));
        }
        Ok(())
    }

    /// Update the name index after a successful Object_Name write.
    ///
    /// Call this after `write_property(OBJECT_NAME, …)` succeeds. A name
    /// that changed moves Database_Revision (#2669); writing the name the
    /// object already had doesn't.
    pub fn update_name_index(&mut self, oid: &ObjectIdentifier) {
        if let Some(obj) = self.objects.get(oid) {
            let name = obj.object_name();
            // Remove any old name mapping for this OID, noting whether it
            // was the name the object has now.
            let mut renamed = true;
            self.name_index.retain(|old, v| {
                if v != oid {
                    return true;
                }
                renamed &= old != name;
                false
            });
            // Insert the current name
            self.name_index.insert(name.to_string(), *oid);
            if renamed {
                self.list_renamed(oid);
            }
        }
    }

    /// Get a shared reference to an object by identifier.
    pub fn get(&self, oid: &ObjectIdentifier) -> Option<&dyn BACnetObject> {
        self.objects.get(oid).map(|object| object as _)
    }

    /// The datatype and shape of `property` on the object `oid` names: the
    /// object's metadata row's
    /// ([`object_value_type`](crate::property_metadata::object_value_type)),
    /// or the standard one for its type when the database doesn't hold it,
    /// so a request naming a missing object still decodes its value as the
    /// property's datatype implies.
    pub fn value_type(
        &self,
        oid: &ObjectIdentifier,
        property: bacnet_types::enums::PropertyIdentifier,
    ) -> Option<crate::property_metadata::ValueType> {
        match self.get(oid) {
            Some(object) => crate::property_metadata::object_value_type(object, property),
            None => crate::property_metadata::standard_value_type(oid.object_type(), property),
        }
    }

    /// Get a mutable reference to an object by identifier.
    #[inline]
    pub fn get_mut(&mut self, oid: &ObjectIdentifier) -> Option<&mut (dyn BACnetObject + '_)> {
        if let Some(object) = self.objects.get_mut(oid) {
            Some(object.as_mut())
        } else {
            None
        }
    }

    /// The object stored at `oid` as the concrete type `T`, or `None` when it
    /// is another type, or an adapter around a `T` that
    /// [`with_object_adapter`](Self::with_object_adapter) installed. This
    /// reflects the stored object itself, never its `Box`: downcasting the
    /// box would match the blanket `StoredObject` impl on `Box` and miss
    /// every time.
    pub(crate) fn stored_as<T: 'static>(&self, oid: &ObjectIdentifier) -> Option<&T> {
        let object = self.objects.get(oid)?;
        object
            .as_stored_any(crate::traits::ObjectStorageAccess(()))
            .downcast_ref()
    }

    /// The mutable form of [`stored_as`](Self::stored_as), with the same
    /// limits.
    pub(crate) fn stored_as_mut<T: 'static>(&mut self, oid: &ObjectIdentifier) -> Option<&mut T> {
        let object: &mut (dyn BACnetObject + 'static) = self.objects.get_mut(oid)?.as_mut();
        object
            .as_stored_any_mut(crate::traits::ObjectStorageAccess(()))
            .downcast_mut()
    }

    /// The stored object itself, with the `'static` bound the crate's
    /// concrete access needs.
    pub(crate) fn stored_object_mut(
        &mut self,
        oid: &ObjectIdentifier,
    ) -> Option<&mut (dyn BACnetObject + 'static)> {
        Some(self.objects.get_mut(oid)?.as_mut())
    }

    /// Whether an Event Enrollment object's private evaluator state requires a
    /// successful reset before reuse.
    pub fn enrollment_eval_state_invalidated(&self, oid: &ObjectIdentifier) -> bool {
        self.invalid_enrollment_eval_state.contains(oid)
    }

    /// Mark or clear the reset requirement for Event Enrollment private state.
    pub fn set_enrollment_eval_state_invalidated(
        &mut self,
        oid: ObjectIdentifier,
        invalidated: bool,
    ) {
        if invalidated {
            self.invalid_enrollment_eval_state.insert(oid);
        } else {
            self.invalid_enrollment_eval_state.remove(&oid);
        }
    }

    /// Return database-owned monitored-source state for a custom Event
    /// Enrollment object.
    pub fn enrollment_eval_source(
        &self,
        oid: &ObjectIdentifier,
    ) -> Option<EventEnrollmentMonitoredSource> {
        self.enrollment_eval_sources.get(oid).copied()
    }

    /// Store database-owned monitored-source state for a custom Event
    /// Enrollment object.
    pub fn set_enrollment_eval_source(
        &mut self,
        oid: ObjectIdentifier,
        source: Option<EventEnrollmentMonitoredSource>,
    ) {
        if let Some(source) = source {
            self.enrollment_eval_sources.insert(oid, source);
        } else {
            self.enrollment_eval_sources.remove(&oid);
        }
    }

    fn invalidate_enrollments_monitoring(&mut self, monitored_oid: &ObjectIdentifier) {
        let affected = self
            .objects
            .iter()
            .filter_map(|(oid, object)| {
                let source = object
                    .enrollment_eval()
                    .and_then(|eval| eval.eval_source())
                    .flatten()
                    .or_else(|| self.enrollment_eval_sources.get(&oid).copied());
                source
                    .is_some_and(|source| source.0 == *monitored_oid)
                    .then_some(oid)
            })
            .collect::<Vec<_>>();
        self.invalid_enrollment_eval_state.extend(affected);
    }

    /// Remove an object by identifier. Installed Audit membership protection
    /// returns an error before removing the object or changing indexes.
    /// Pulse Converters whose Input_Reference names a removed object have
    /// the reference judged again, as [`add`](Self::add) does. A removed
    /// Schedule gives up the slots it holds on its targets: the NULLs are
    /// queued for the server, which writes them under its next guard and
    /// fans COV out (#2264). Without a server they wait in the queue. A
    /// timed object retires ([`Timed::retire`], as
    /// [`Retirement::Removed`]) before it is handed back, so a Load Control
    /// ends a request under way, tells its application to stop and saves
    /// the ended request (#2479). A removed object leaves the local
    /// Device's Object_List and moves Database_Revision
    /// ([`object_list`](Self::object_list), #2669).
    ///
    /// [`Timed::retire`]: crate::traits::Timed::retire
    pub fn remove(
        &mut self,
        oid: &ObjectIdentifier,
    ) -> Result<Option<Box<dyn BACnetObject>>, Error> {
        self.check_removable(oid)?;
        Ok(self.take_out(oid))
    }

    /// [`remove`](Self::remove) past its checks.
    fn take_out(&mut self, oid: &ObjectIdentifier) -> Option<Box<dyn BACnetObject>> {
        self.trend_poll.retire(oid);
        let mut obj = self.objects.remove(oid)?;
        self.name_index.remove(obj.object_name());
        if let Some(type_set) = self.type_index.get_mut(&oid.object_type()) {
            type_set.retain(|o| o != oid);
        }
        self.list_removed(oid);
        self.audit_membership_changed(*oid, false);
        self.end_removed(*oid, obj.as_mut());
        self.membership_changed(*oid, false);
        self.sc_port_membership_changed(*oid);
        Some(obj)
    }

    /// End `object`, out of the database from under `oid`, as an object
    /// leaving it for good: what [`remove`](Self::remove) and
    /// [`retire_refused`](Self::retire_refused) both do (#2882). An Audit
    /// Reporter's status is told; an Event Enrollment's evaluator state is
    /// reset and its source cleared; a timed object retires as
    /// [`Retirement::Removed`]; a Schedule or Staging object's NULLs for the
    /// slots it holds are queued. The records kept under `oid` move only
    /// while nothing else has been added there since: the enrollments
    /// that monitored the object are marked for a reset, its database-held
    /// evaluator source goes, and a reset of its own that failed
    /// (Event_Detection_Enable FALSE) is recorded, so that the object added
    /// back under `oid` is reset before it evaluates.
    fn end_removed(&mut self, oid: ObjectIdentifier, object: &mut dyn BACnetObject) {
        if let Some(reporter) = object.audit_reporter() {
            reporter.status_internal().configuration_changed();
        }
        let reset = object.enrollment_eval_mut().map(|eval| {
            let reset = eval.set_eval_state(Default::default()).is_ok();
            let _ = eval.set_eval_source(None);
            reset
        });
        if !self.objects.contains_key(&oid) {
            self.invalidate_enrollments_monitoring(&oid);
            self.enrollment_eval_sources.remove(&oid);
            self.set_enrollment_eval_state_invalidated(oid, reset == Some(false));
        }
        retire(object, Retirement::Removed);
        self.commander_removed(oid, object);
    }

    /// Whether [`remove`](Self::remove) would take the object at `oid` out:
    /// OBJECT / OBJECT_DELETION_NOT_PERMITTED while a running runtime holds
    /// it (the Network Port a server or endpoint registered, the
    /// certificate Files of a BACnet/SC port while the database is served,
    /// or the Device and Audit Reporters an installed Audit runtime
    /// protects). The bundled server's DeleteObject refuses with this
    /// answer too.
    pub fn check_removable(&self, oid: &ObjectIdentifier) -> Result<(), Error> {
        self.check_network_port_membership(oid)?;
        self.check_certificate_file_membership(oid)?;
        self.check_audit_membership(oid, false)
    }

    /// List all object identifiers in the database.
    pub fn list_objects(&self) -> Vec<ObjectIdentifier> {
        self.objects.keys().copied().collect()
    }

    /// Find all objects of a given type.
    ///
    /// Returns a `Vec` of `ObjectIdentifier`s whose object type matches `object_type`.
    /// Useful for WhoHas, object enumeration, and similar queries.
    ///
    /// They come in the order the objects were added: an object replaced
    /// under the same identifier keeps its place, and one removed and added
    /// again goes last.
    pub fn find_by_type(&self, object_type: ObjectType) -> Vec<ObjectIdentifier> {
        self.type_index
            .get(&object_type)
            .cloned()
            .unwrap_or_default()
    }

    /// Iterate over all `(ObjectIdentifier, &dyn BACnetObject)` pairs.
    ///
    /// Avoids the double-lookup pattern of `list_objects()` followed by `get()`.
    pub fn iter_objects(&self) -> impl Iterator<Item = (ObjectIdentifier, &dyn BACnetObject)> {
        self.objects.iter().map(|(oid, object)| (oid, object as _))
    }

    /// Bind one clock reader to the database and every object it contains.
    ///
    /// Devices added after this call receive the same reader in [`add`](Self::add).
    pub fn set_clock_reader(&mut self, clock: Option<Arc<dyn ClockReader>>) {
        self.clocks.clock = clock;
        self.rebind_clocks();
        self.lend_sc_clock_internal();
    }

    /// Bind one process-local monotonic source to the database and every
    /// object it contains, through [`Timed::bind_clocks`].
    ///
    /// Objects added later receive it in [`add`](Self::add). Deadlines the
    /// objects arm, and the instants a host passes to
    /// [`Timed::advance_monotonic_time`], are on this clock's time base. The
    /// bundled server binds the time since its monotonic task started.
    ///
    /// [`Timed::bind_clocks`]: crate::traits::Timed::bind_clocks
    /// [`Timed::advance_monotonic_time`]: crate::traits::Timed::advance_monotonic_time
    pub fn set_monotonic_clock(&mut self, clock: Option<Arc<MonotonicClock>>) {
        self.trend_poll.clear();
        self.clocks.monotonic = clock;
        self.rebind_clocks();
    }

    /// Bind the waker objects call when a write arms a monotonic deadline to
    /// every contained object, and to each one added later, so the host's
    /// monotonic pass looks again sooner than its next routine wake (#1384).
    pub fn set_deadline_waker(&mut self, waker: Option<Arc<DeadlineWaker>>) {
        self.clocks.deadline_waker = waker;
        self.rebind_clocks();
    }

    /// The device is starting: call [`Timed::start_output`] on every timed
    /// object, as a server does once before it shares the database (#1526).
    ///
    /// [`Timed::start_output`]: crate::traits::Timed::start_output
    pub fn start_outputs(&mut self) {
        self.objects.for_each_mut(|_, object| {
            if let Some(timed) = object.timed() {
                timed.start_output();
            }
        });
    }

    /// The device isn't starting after all: call [`Timed::release_output`]
    /// on every timed object, so what a start began
    /// ([`start_outputs`](Self::start_outputs)) stops, while what the
    /// objects hold, in memory and in storage, stays for the next start
    /// (#2479, #2752). The bundled server calls it when its start fails or
    /// is dropped after driving the outputs.
    ///
    /// [`Timed::release_output`]: crate::traits::Timed::release_output
    pub fn release_outputs(&mut self) {
        self.objects.for_each_mut(|_, object| {
            if let Some(timed) = object.timed() {
                timed.release_output();
            }
        });
    }

    /// Undo what a refused start began, before the database goes back to
    /// its caller: the outputs it drove
    /// ([`release_outputs`](Self::release_outputs)), and a registered
    /// Network Port it published, once the port's owner has gone
    /// ([`withdraw_network_port_internal`](Self::withdraw_network_port_internal)).
    /// The server's refused start and the endpoint's both take this one
    /// step (#2752, #2766).
    #[doc(hidden)]
    pub fn undo_refused_start_internal(&mut self) {
        self.release_outputs();
        self.withdraw_network_port_internal();
    }

    /// Hand the database's clocks to every timed object again, after one of
    /// them changed.
    fn rebind_clocks(&mut self) {
        let clocks = &self.clocks;
        self.objects.for_each_mut(|_, object| {
            if let Some(timed) = object.timed() {
                timed.bind_clocks(clocks);
            }
        });
    }

    /// How many blink-warn notifications the Lighting Output or Binary
    /// Lighting Output at `oid` has asked for. A conformance-test channel,
    /// not a BACnet property or host callback, so built only for tests and
    /// with the `test-support` feature; `None` for any other object.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn lighting_blink_count_internal(&mut self, oid: &ObjectIdentifier) -> Option<u64> {
        use crate::lighting::{BinaryLightingOutputObject, LightingOutputObject};
        let object = self
            .objects
            .get_mut(oid)?
            .as_mut()
            .as_stored_any_mut(crate::traits::ObjectStorageAccess(()));
        if object.is::<LightingOutputObject>() {
            return object
                .downcast_mut::<LightingOutputObject>()
                .map(|object| object.lighting_blink_count());
        }
        object
            .downcast_mut::<BinaryLightingOutputObject>()
            .map(|object| object.lighting_blink_count())
    }

    /// The state to drive the physical output of the Binary Output at `oid`
    /// to, ON as `true`: [`BinaryOutputObject::physical_output`], its
    /// Present_Value through Polarity in service and the state it was
    /// driven to while Out_Of_Service is TRUE (#2580). `None` for an
    /// unknown object, another type, or a Binary Output an adapter wraps.
    ///
    /// [`BinaryOutputObject::physical_output`]: crate::binary::BinaryOutputObject::physical_output
    pub fn physical_output(&self, oid: &ObjectIdentifier) -> Option<bool> {
        self.stored_as::<crate::binary::BinaryOutputObject>(oid)
            .map(crate::binary::BinaryOutputObject::physical_output)
    }

    /// Read one coherent sample from the database's shared clock.
    pub fn clock_frame(&self) -> Option<ClockFrame> {
        self.clocks.clock.as_ref()?.read_clock()
    }

    #[doc(hidden)]
    pub fn event_sequence_internal(&self) -> Arc<EventSequence> {
        Arc::clone(&self.event_sequence)
    }

    /// Consume the next Device-local EventNotification sequence number.
    ///
    /// The counter wraps modulo 65536 as required by the timestamp production.
    #[doc(hidden)]
    pub fn next_event_sequence_number(&mut self) -> u16 {
        let reservation = self.reserve_event_sequence_number();
        let number = reservation.number();
        let confirmed = self.confirm_event_sequence_number(reservation);
        debug_assert!(
            confirmed,
            "a reservation cannot become stale without mutation"
        );
        number
    }

    /// Reserve the current sequence number without consuming it.
    #[doc(hidden)]
    pub fn reserve_event_sequence_number(&self) -> EventSequenceReservation {
        EventSequenceReservation {
            number: self.event_sequence.current(),
        }
    }

    /// Consume an exact reservation if it is still current.
    #[doc(hidden)]
    pub fn confirm_event_sequence_number(&mut self, reservation: EventSequenceReservation) -> bool {
        self.event_sequence.confirm(reservation.number)
    }

    /// Visit every `(ObjectIdentifier, &mut dyn BACnetObject)` pair.
    ///
    /// Mutable counterpart to [`iter_objects`](Self::iter_objects), used by
    /// the intrinsic-reporting tick task to advance pending transitions. A
    /// callback is used (rather than a returned `impl Iterator`) so the
    /// `&mut dyn BACnetObject` borrow is tied to this call's lifetime.
    pub fn for_each_object_mut<F>(&mut self, mut f: F)
    where
        F: FnMut(ObjectIdentifier, &mut dyn BACnetObject),
    {
        self.objects
            .for_each_mut(|oid, object| f(oid, object.as_mut()));
    }

    /// The objects one GetEventInformation, GetAlarmSummary or
    /// GetEnrollmentSummary request has to read, in identifier order
    /// (#2920): every object but those whose
    /// [`event_standing`](BACnetObject::event_standing) rules them out.
    ///
    /// Those are the objects that answered
    /// [`Active`](crate::traits::EventStanding::Active) or
    /// [`Unknown`](crate::traits::EventStanding::Unknown) after their last
    /// mutable borrow ended, and the object last borrowed mutably, which
    /// hasn't been asked since. `with_quiet` adds the
    /// [`Quiet`](crate::traits::EventStanding::Quiet) ones, for a
    /// GetEnrollmentSummary whose filters admit an object in NORMAL with
    /// every transition acknowledged. An object given here need not be in
    /// an answer: the request checks what each one reads. Its length is
    /// what a request's object budget counts.
    pub fn event_walk(&self, with_quiet: bool) -> EventWalk<'_> {
        self.objects.event_walk(with_quiet)
    }

    /// The objects [`event_walk`](Self::event_walk) names, each with its
    /// identifier, in identifier order: what a request that reads them all
    /// iterates, without a lookup for each.
    pub fn event_objects(
        &self,
        with_quiet: bool,
    ) -> Vec<(ObjectIdentifier, &(dyn BACnetObject + 'static))> {
        self.objects.event_objects(with_quiet)
    }

    /// How many objects of `object_type` the database holds.
    pub fn count_by_type(&self, object_type: ObjectType) -> usize {
        self.type_index.get(&object_type).map_or(0, Vec::len)
    }

    /// Number of objects in the database.
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    /// Whether the database is empty.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
}

/// Tell an object leaving the database that it is going, and how (#2479).
fn retire(object: &mut dyn BACnetObject, retirement: Retirement) {
    if let Some(timed) = object.timed() {
        timed.retire(retirement);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod test_wrapper;

#[cfg(test)]
mod network_port_tests;

#[cfg(test)]
mod addable_tests;
