//! Staging writes whose new state an object saves first (#1270).
//!
//! A Notification Forwarder saves a written Recipient_List or
//! Subscribed_Recipients, a Notification Class a written Recipient_List
//! (#1315), an Access Rights object a written rule array, Enable (#1392) or
//! Accompaniment (#1393), an Audit Log a Enable or Buffer_Size change,
//! a Timer or Channel the configuration a peer writes to it (#2243), a
//! Color or Color Temperature a written default (#1956), a Trend Log,
//! Trend Log Multiple or Event Log a written reporting setting (#1952),
//! an analog, binary or multi-state object, Access Door, Access Zone,
//! Event or Alert Enrollment a written reporting setting (#2331), an
//! analog, binary or multi-state object, an Access Door, an Access Zone or
//! an Event Enrollment a written event algorithm parameter too (#2331),
//! a multi-state object a written State_Text (#2414), and those
//! objects, a Timer, a Channel, the three logs, a Notification Class or
//! Forwarder, an Access Rights object, a Device, the two lighting outputs
//! and the two colour objects a written Description (#2364), an Audit Log
//! its written Description too (#2407), a Device a written UTC_Offset or
//! Daylight_Savings_Status (#2395), and a Load
//! Control the shed request, Enable, Description and Shed_Levels elements a
//! peer writes (#2479, #2502),
//! before serving it, and refuses the write if the save fails. So
//! that the save never runs while the database guard is held, a request
//! that makes such a write stages it first ([`DurableWrites`]): under the
//! guard the object queues the save, the request awaits it with the guard
//! dropped, and then runs as it always has, the object taking the saved
//! state or refusing the write; an object whose stage something changed
//! meanwhile saves the write again under the guard instead, and refuses it
//! if that save fails (#2431). The request releases what it staged in the
//! critical section that makes the write. An application's Audit Log purge (#1238) is staged the
//! same way.
//!
//! A request stages once per object, handing it all of the request's writes
//! to it in order, and the object folds them into one save (#1423): a
//! WritePropertyMultiple that provisions an Access Rights object saves its
//! rule arrays and Enable together, off the guard.
//!
//! Under a policy that decides mutations, a WritePropertyMultiple decides its
//! attempts before staging any, and stages only those allowed (#1321, #2032).
//! The handler then answers each attempt from the decision made ahead
//! instead of asking again (`mutations::wpm_ahead`).
//!
//! Other requests read and write the database while the save runs. One that
//! stages a write to the same object waits for the first to land; requests
//! that stage writes to several objects stage them in object order, so two
//! of them never wait on each other.
//!
//! [`DurableWrites`]: bacnet_objects::durable::DurableWrites

use std::sync::Arc;
use std::time::Duration;

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::durable::{PendingWrite, SaveWait, StageStep, StorageRelease};
use bacnet_services::list_manipulation::ListElementRequest;
use bacnet_services::wpm::{
    WritePropertyAttempt, WritePropertyMultipleCursor, WritePropertyMultipleEvent,
};
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::Bytes;
use tokio::sync::RwLock;

use crate::handlers;

/// How long a request that found an object busy waits before it stages
/// again. The object drops a staged write its request has forgotten after a
/// while, so a retry gets through even then.
pub(super) const BUSY_RECHECK: Duration = Duration::from_secs(1);

/// One change a request is about to make to an object that may save it.
pub(super) struct DurableTarget {
    oid: ObjectIdentifier,
    change: Change,
}

enum Change {
    /// A property write.
    Write {
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: TargetValue,
    },
    /// The application's purge of the object's records.
    Purge,
}

enum TargetValue {
    /// The decoded written value, localized under the guard as the handler
    /// localizes it.
    Written(PropertyValue),
    /// The list an AddListElement (`remove` false) or RemoveListElement
    /// leaves, computed under the guard from the stored list.
    ListEdit { service_data: Bytes, remove: bool },
}

/// Whether a bundled object of `oid`'s type may save a write of `property`
/// first. A forwarder saves its Recipient_List and Subscribed_Recipients, a
/// Notification Class its Recipient_List, an Audit Log its Enable and
/// Buffer_Size, an Access Rights object its two rule arrays, Enable
/// (property 133) and Accompaniment, a Timer its
/// State_Change_Values, List_Of_Object_Property_References and
/// Default_Timeout (#2312), and a
/// Channel its members, Execution_Delay, Channel_Number, Control_Groups and
/// Allow_Group_Delay_Inhibit (#2243), a colour object its default
/// (#1956), with Tags as the other objects with a profile do, the three
/// logs the reporting settings they keep (#1952), a Trend Log its two COV
/// settings too, the nine analog, binary and multi-state object types
/// those reporting settings beside their Tags, and Access Door, Access Zone,
/// Event Enrollment and Alert Enrollment the same reporting settings
/// (#2331). The nine analog, binary and multi-state types, Access Door,
/// Access Zone and Event Enrollment save their event algorithm parameters
/// too (the two time delays, an analog object's limits, Deadband and
/// Limit_Enable, Alarm_Value, Alarm_Values, a door's Fault_Values and
/// Masked_Alarm_Values, and an enrollment's Event_Parameters,
/// Fault_Parameters and Time_Delay_Normal; [`kept_parameter`]), and the
/// three multi-state types a written State_Text (#2414). A Timer, a
/// Channel, the thirteen types
/// with a reporting store,
/// the three logs, a Notification Class, a forwarder, an Access Rights
/// object, a Device, a Lighting Output, a Binary Lighting Output and the
/// two colour objects keep a written Description too (#2364), and an
/// Audit Log does (#2407). A Device keeps a written UTC_Offset and
/// Daylight_Savings_Status in its Tags storage (#2395). A Load
/// Control keeps its four request properties, Enable, a written
/// Description (#2479) and the Shed_Levels elements written (#2502).
/// Under a policy that decides mutations, every attempt of a
/// WritePropertyMultiple is decided ahead of the handler (#2032); of
/// those allowed, these are the ones staged (#1321).
///
/// An object type that takes up [`DurableWrites`] is listed here too, or
/// the server never stages its writes and they save in place under the
/// guard (see "Adding an object" in [`bacnet_objects::durable`]).
///
/// [`DurableWrites`]: bacnet_objects::durable::DurableWrites
fn may_save(oid: ObjectIdentifier, property: PropertyIdentifier) -> bool {
    match oid.object_type() {
        ObjectType::NOTIFICATION_FORWARDER => matches!(
            property,
            PropertyIdentifier::RECIPIENT_LIST
                | PropertyIdentifier::SUBSCRIBED_RECIPIENTS
                | PropertyIdentifier::DESCRIPTION
        ),
        // And a written Description (#2407).
        ObjectType::AUDIT_LOG => matches!(
            property,
            PropertyIdentifier::ENABLE
                | PropertyIdentifier::BUFFER_SIZE
                | PropertyIdentifier::DESCRIPTION
        ),
        ObjectType::NOTIFICATION_CLASS => matches!(
            property,
            PropertyIdentifier::RECIPIENT_LIST | PropertyIdentifier::DESCRIPTION
        ),
        // A colour object saves a written default with its output (#1956),
        // and a written Description (#2364).
        ObjectType::COLOR => matches!(
            property,
            PropertyIdentifier::TAGS
                | PropertyIdentifier::DEFAULT_COLOR
                | PropertyIdentifier::DESCRIPTION
        ),
        ObjectType::COLOR_TEMPERATURE => matches!(
            property,
            PropertyIdentifier::TAGS
                | PropertyIdentifier::DEFAULT_COLOR_TEMPERATURE
                | PropertyIdentifier::DESCRIPTION
        ),
        ObjectType::ANALOG_VALUE
        | ObjectType::BINARY_VALUE
        | ObjectType::MULTI_STATE_VALUE
        | ObjectType::ANALOG_INPUT
        | ObjectType::BINARY_INPUT
        | ObjectType::MULTI_STATE_INPUT
        | ObjectType::ANALOG_OUTPUT
        | ObjectType::BINARY_OUTPUT
        | ObjectType::MULTI_STATE_OUTPUT => {
            property == PropertyIdentifier::TAGS
                || kept_with_reporting(property)
                || kept_parameter(oid.object_type(), property)
        }
        // These keep a written Description in their Tags storage (#2364).
        ObjectType::LIGHTING_OUTPUT | ObjectType::BINARY_LIGHTING_OUTPUT => matches!(
            property,
            PropertyIdentifier::TAGS | PropertyIdentifier::DESCRIPTION
        ),
        // A Device keeps the zone halves a peer writes there too (#2395).
        ObjectType::DEVICE => matches!(
            property,
            PropertyIdentifier::TAGS
                | PropertyIdentifier::DESCRIPTION
                | PropertyIdentifier::UTC_OFFSET
                | PropertyIdentifier::DAYLIGHT_SAVINGS_STATUS
        ),
        ObjectType::ACCESS_RIGHTS => matches!(
            property,
            PropertyIdentifier::POSITIVE_ACCESS_RULES
                | PropertyIdentifier::NEGATIVE_ACCESS_RULES
                | PropertyIdentifier::ENABLE
                | PropertyIdentifier::ACCOMPANIMENT
                | PropertyIdentifier::DESCRIPTION
        ),
        ObjectType::TIMER => matches!(
            property,
            PropertyIdentifier::STATE_CHANGE_VALUES
                | PropertyIdentifier::LIST_OF_OBJECT_PROPERTY_REFERENCES
                | PropertyIdentifier::DEFAULT_TIMEOUT
                | PropertyIdentifier::DESCRIPTION
        ),
        ObjectType::CHANNEL => matches!(
            property,
            PropertyIdentifier::LIST_OF_OBJECT_PROPERTY_REFERENCES
                | PropertyIdentifier::EXECUTION_DELAY
                | PropertyIdentifier::CHANNEL_NUMBER
                | PropertyIdentifier::CONTROL_GROUPS
                | PropertyIdentifier::ALLOW_GROUP_DELAY_INHIBIT
                | PropertyIdentifier::DESCRIPTION
        ),
        ObjectType::TREND_LOG => {
            kept_with_reporting(property)
                || matches!(
                    property,
                    PropertyIdentifier::CLIENT_COV_INCREMENT
                        | PropertyIdentifier::COV_RESUBSCRIPTION_INTERVAL
                )
        }
        ObjectType::ACCESS_DOOR | ObjectType::ACCESS_ZONE | ObjectType::EVENT_ENROLLMENT => {
            kept_with_reporting(property) || kept_parameter(oid.object_type(), property)
        }
        ObjectType::TREND_LOG_MULTIPLE | ObjectType::EVENT_LOG | ObjectType::ALERT_ENROLLMENT => {
            kept_with_reporting(property)
        }
        ObjectType::LOAD_CONTROL => matches!(
            property,
            PropertyIdentifier::REQUESTED_SHED_LEVEL
                | PropertyIdentifier::START_TIME
                | PropertyIdentifier::SHED_DURATION
                | PropertyIdentifier::DUTY_WINDOW
                | PropertyIdentifier::ENABLE
                | PropertyIdentifier::DESCRIPTION
                | PropertyIdentifier::SHED_LEVELS
        ),
        _ => false,
    }
}

/// What the logs (#1952) and the objects with a reporting store (#2331)
/// keep: the reporting settings, and Description beside them (#2364).
fn kept_with_reporting(property: PropertyIdentifier) -> bool {
    reporting_row(property) || property == PropertyIdentifier::DESCRIPTION
}

/// The event algorithm parameters an object with a reporting store keeps
/// once written (#2331): Time_Delay and Time_Delay_Normal on the analog,
/// binary and multi-state Input, Output and Value objects, Access Door and
/// Access Zone; High_Limit, Low_Limit, Deadband and Limit_Enable on the
/// analog ones; Alarm_Value on a Binary Input or Value; Alarm_Values on a
/// Multi-state Input or Value, an Access Door and an Access Zone;
/// Fault_Values and Masked_Alarm_Values on an Access Door; Event_Parameters,
/// Fault_Parameters and Time_Delay_Normal on an Event Enrollment; and
/// State_Text on a Multi-state Input, Output and Value (#2414), no event
/// algorithm parameter but a row of the same table. Its count bounds the
/// Alarm_Values entries the object takes, so a WritePropertyMultiple that
/// adds a state and lists it stages both, and the list is checked against
/// the count the request's own State_Text leaves.
/// The list is the object crate's, so the two can't drift: a parameter the
/// object keeps and this left out would save in place under the guard.
fn kept_parameter(object_type: ObjectType, property: PropertyIdentifier) -> bool {
    bacnet_objects::snapshot::write_config::keeps_parameter(object_type, property)
}

/// The reporting settings every intrinsic reporter keeps once written: the
/// logs (#1952) and the objects with a reporting store (#2331).
fn reporting_row(property: PropertyIdentifier) -> bool {
    matches!(
        property,
        PropertyIdentifier::NOTIFICATION_CLASS
            | PropertyIdentifier::EVENT_ENABLE
            | PropertyIdentifier::NOTIFY_TYPE
            | PropertyIdentifier::EVENT_DETECTION_ENABLE
            | PropertyIdentifier::EVENT_MESSAGE_TEXTS_CONFIG
            | PropertyIdentifier::EVENT_ALGORITHM_INHIBIT_REF
            | PropertyIdentifier::EVENT_ALGORITHM_INHIBIT
    )
}

/// The value type of `property` on a bundled object of `oid`'s type. No
/// type [`may_save`] admits states its own value type on a row, so the
/// standard one is the object's, and a value decodes here as the handler
/// decodes it after asking the object.
fn value_type(
    oid: ObjectIdentifier,
    property: PropertyIdentifier,
) -> Option<bacnet_objects::property_metadata::ValueType> {
    bacnet_objects::property_metadata::standard_value_type(oid.object_type(), property)
}

impl DurableTarget {
    /// The write a WriteProperty request makes, if its object may save it.
    pub(super) fn write_property(service_data: &[u8]) -> Vec<Self> {
        let Ok(request) = WritePropertyRequest::decode(service_data) else {
            return Vec::new();
        };
        if !may_save(request.object_identifier, request.property_identifier) {
            return Vec::new();
        }
        let Ok(value) = bacnet_device_core::write::decode_write_property_value(
            request.property_identifier,
            value_type(request.object_identifier, request.property_identifier),
            request.property_array_index,
            &request.property_value,
        ) else {
            return Vec::new();
        };
        vec![Self::write(
            request.object_identifier,
            request.property_identifier,
            request.property_array_index,
            TargetValue::Written(value),
        )]
    }

    fn write(
        oid: ObjectIdentifier,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: TargetValue,
    ) -> Self {
        Self {
            oid,
            change: Change::Write {
                property,
                array_index,
                value,
            },
        }
    }

    /// The attempts of a WritePropertyMultiple request on objects that may
    /// save them, in wire order, each with the write it makes. They end at
    /// the first such attempt whose value doesn't decode, since the request
    /// stops there, as it does at an undecodable suffix.
    pub(super) fn write_property_multiple(
        service_data: &[u8],
    ) -> Vec<(WritePropertyAttempt, Self)> {
        let mut cursor = WritePropertyMultipleCursor::new(service_data);
        let mut attempts = Vec::new();
        while let Ok(Some(event)) = cursor.next_event() {
            let WritePropertyMultipleEvent::WriteAttempt(attempt) = event else {
                continue;
            };
            let reference = &attempt.reference;
            let oid = reference.object_identifier;
            let property = PropertyIdentifier::from_raw(reference.property_identifier);
            if !may_save(oid, property) {
                continue;
            }
            let Ok(value) = bacnet_device_core::write::decode_write_property_value(
                property,
                value_type(oid, property),
                reference.property_array_index,
                &attempt.value,
            ) else {
                break;
            };
            let index = reference.property_array_index;
            let target = Self::write(oid, property, index, TargetValue::Written(value));
            attempts.push((attempt, target));
        }
        attempts
    }

    /// The writes of `attempts` to stage, in object order and then request
    /// order; [`stage`] hands each object its writes together. `allowed`
    /// decides each attempt in turn before it is staged (#1321). The request
    /// stops at one it denies, so neither that attempt nor any after it is
    /// staged or decided.
    pub(super) fn in_object_order(
        attempts: Vec<(WritePropertyAttempt, Self)>,
        mut allowed: impl FnMut(&WritePropertyAttempt) -> bool,
    ) -> Vec<Self> {
        let mut targets: Vec<Self> = attempts
            .into_iter()
            .map_while(|(attempt, target)| allowed(&attempt).then_some(target))
            .collect();
        targets.sort_by_key(|target| {
            (
                target.oid.object_type().to_raw(),
                target.oid.instance_number(),
            )
        });
        targets
    }

    /// The write an AddListElement or RemoveListElement request makes, if
    /// its object may save it.
    pub(super) fn list_element(service_data: &Bytes, remove: bool) -> Vec<Self> {
        let Ok(request) = ListElementRequest::decode(service_data) else {
            return Vec::new();
        };
        if !may_save(request.object_identifier, request.property_identifier) {
            return Vec::new();
        }
        vec![Self::write(
            request.object_identifier,
            request.property_identifier,
            request.property_array_index,
            TargetValue::ListEdit {
                service_data: service_data.clone(),
                remove,
            },
        )]
    }

    /// A local property write, if its object may save it.
    pub(super) fn local(
        oid: ObjectIdentifier,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: &PropertyValue,
    ) -> Vec<Self> {
        if !may_save(oid, property) {
            return Vec::new();
        }
        vec![Self::write(
            oid,
            property,
            array_index,
            TargetValue::Written(value.clone()),
        )]
    }

    /// The application's purge of `oid`, if it names an Audit Log, the one
    /// object type that purges.
    pub(super) fn purge(oid: ObjectIdentifier) -> Vec<Self> {
        if oid.object_type() != ObjectType::AUDIT_LOG {
            return Vec::new();
        }
        vec![Self {
            oid,
            change: Change::Purge,
        }]
    }
}

impl TargetValue {
    /// The value the write leaves, worked out under the guard as the handler
    /// works it out. `None` when a list edit cannot be worked out.
    fn resolve(
        &self,
        db: &ObjectDatabase,
        oid: ObjectIdentifier,
        property: PropertyIdentifier,
    ) -> Option<PropertyValue> {
        match self {
            Self::Written(value) => Some(bacnet_device_core::write::localize(
                db,
                oid,
                property,
                value.clone(),
            )),
            Self::ListEdit {
                service_data,
                remove,
            } => handlers::edited_list_value(db, service_data, *remove),
        }
    }
}

/// Stage one object's changes under the guard: `group` holds the request's
/// changes to that object, in request order. `None` when there is nothing
/// to stage: the object is gone or does not save, or its first written list
/// cannot be worked out. The writes go to the object together, so it can
/// fold them into one save.
fn stage_group(group: &[DurableTarget], db: &mut ObjectDatabase) -> Option<StageStep> {
    let first = group.first()?;
    let oid = first.oid;
    if matches!(first.change, Change::Purge) {
        return Some(db.get_mut(&oid)?.durable_writes()?.stage_purge());
    }
    let mut writes = Vec::with_capacity(group.len());
    for target in group {
        let Change::Write {
            property,
            array_index,
            value,
        } = &target.change
        else {
            break;
        };
        // The request stops at a list it cannot edit; stage what comes first.
        let Some(value) = value.resolve(db, oid, *property) else {
            break;
        };
        writes.push(PendingWrite {
            property: *property,
            array_index: *array_index,
            value,
        });
    }
    if writes.is_empty() {
        return None;
    }
    Some(db.get_mut(&oid)?.durable_writes()?.stage_writes(&writes))
}

/// The objects a request staged writes on, each with the wait its stage
/// gave, which shows the object the stage is this request's.
#[must_use = "release staged writes in the critical section that makes them"]
pub(super) struct StagedWrites(Vec<(ObjectIdentifier, SaveWait)>);

impl StagedWrites {
    /// Release every staged write. Call it under the guard of the critical
    /// section that made the writes, after the writes. An object whose
    /// staged write was not taken saves the state it serves at once.
    pub(super) fn release(self, db: &mut ObjectDatabase) {
        for (oid, staged) in self.0 {
            if let Some(writes) = db.get_mut(&oid).and_then(|object| object.durable_writes()) {
                writes.release_staged_write(&staged);
            }
        }
    }
}

/// Requests that found an object busy, per database (by address), so a test
/// can see a request reach its wait for another request's staged save.
#[cfg(test)]
static BUSY_WAITS: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());

/// Note that a request on `db` found an object busy and is about to wait.
/// Only tests count it; otherwise this does nothing.
pub(super) fn note_busy(db: &Arc<RwLock<ObjectDatabase>>) {
    #[cfg(test)]
    {
        let key = Arc::as_ptr(db) as usize;
        let mut counts = BUSY_WAITS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match counts.iter_mut().find(|(at, _)| *at == key) {
            Some((_, count)) => *count += 1,
            None => counts.push((key, 1)),
        }
    }
    #[cfg(not(test))]
    let _ = db;
}

/// How many times requests on `db` have found an object busy.
#[cfg(test)]
pub(super) fn busy_waits(db: &Arc<RwLock<ObjectDatabase>>) -> usize {
    let key = Arc::as_ptr(db) as usize;
    BUSY_WAITS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(at, _)| *at == key)
        .map_or(0, |(_, count)| *count)
}

/// Wait for a staged save with the database guard dropped.
///
/// The save runs on the object's own writer thread, which Tokio cannot see.
/// Awaiting it directly would leave the runtime looking idle, and under a
/// paused test clock (`tokio::time::pause`) an idle runtime jumps virtual
/// time to the next timer: request timeouts would fire while the save was
/// still running. The wait therefore runs on the blocking pool, which keeps a
/// paused clock where it is until the save is done. A pool thread is held
/// only while a staged save is in flight, at most one per object.
pub(super) async fn saved(wait: SaveWait) {
    if wait.is_ready() {
        return;
    }
    let blocking = wait.clone();
    if tokio::task::spawn_blocking(move || blocking.block())
        .await
        .is_err()
    {
        wait.await;
    }
}

/// How long `stop()` waits for durable saves before it warns that storage
/// is holding it up.
pub(super) const SLOW_SAVE_WARNING: Duration = Duration::from_secs(5);
/// How often it warns again while it keeps waiting.
pub(super) const SLOW_SAVE_REPEAT: Duration = Duration::from_secs(30);

/// Settle every staged write in `db` once no request is left to take or
/// release one: `stop()` calls this after joining its requests (#1363).
/// Each object drops what it holds staged and puts storage back to the state
/// it serves, and every save the objects have queued is awaited off the
/// guard, so storage matches what the objects serve when `stop()` returns.
/// The wait has no limit: storage that stalls holds `stop()` up, which is
/// where the objects' drop would block otherwise. A warning names the
/// objects still saving after [`SLOW_SAVE_WARNING`], and again every
/// [`SLOW_SAVE_REPEAT`].
///
/// A second pass takes what the first waited for: an Audit Log batch whose
/// commit was still running, which the log takes once it has landed.
///
/// An application holding the database is not waited for, as with the
/// Command runs `stop()` ends: the objects then settle from a task once it
/// lets go, and in any case put storage back when they are dropped. The
/// one exception is a database with a Trend Log, Trend Log Multiple or
/// Event Log in it: `stop()` then gives the guard [`RELEASE_GUARD_WAIT`],
/// so that a read in flight does not leave a log's storage taken (#2921).
/// `guard_wait` is what the wait for release tasks left of that bound:
/// the two, and every wait for the guard here, share it
/// ([`guard_at_stop`]). A task
/// releasing a dropped local write's stage would look the same, so `stop()`
/// waits for those first ([`StageReleases`], #2495).
pub(super) async fn settle_forgotten(db: &Arc<RwLock<ObjectDatabase>>, mut guard_wait: Duration) {
    for _ in 0..2 {
        let Some(mut guard) = guard_at_stop(db, &mut guard_wait).await else {
            settle_when_free(db);
            return;
        };
        let waits = settle_all(&mut guard);
        drop(guard);
        if waits.is_empty() {
            break;
        }
        wait_for_saves(db, &waits).await;
    }
    release_storage(db, guard_wait).await;
}

/// The database's write guard for `stop()`: at once when it is free.
/// When it is held and the database has logs to let go of
/// ([`logs_at_stop`]), the guard is waited for, for what is left of
/// `guard_wait`, which the wait is taken off: a guard held for a moment,
/// as a read in flight is, lets go well inside it; one the application
/// keeps does not, and a warning then names the logs. Only the guard is
/// timed, never storage. `None` when `stop()` goes on without the guard.
async fn guard_at_stop(
    db: &Arc<RwLock<ObjectDatabase>>,
    guard_wait: &mut Duration,
) -> Option<tokio::sync::OwnedRwLockWriteGuard<ObjectDatabase>> {
    if let Ok(guard) = Arc::clone(db).try_write_owned() {
        return Some(guard);
    }
    // Asked before this queues for the guard, which would shut the read
    // out. With no log to let go of there is nothing to wait for (#2617).
    let logs = logs_at_stop(db)?;
    let started = tokio::time::Instant::now();
    let waited = tokio::time::timeout(*guard_wait, Arc::clone(db).write_owned()).await;
    *guard_wait = guard_wait.saturating_sub(started.elapsed());
    if waited.is_err() {
        warn_still_held(&logs);
    }
    waited.ok()
}

/// How long `stop()` waits for the database guard before its objects let
/// go of their storage: the bound `stop()` gives a dropped write's release
/// tasks ([`StageReleases`]).
pub(super) const RELEASE_GUARD_WAIT: Duration = Duration::from_secs(5);

/// Have every object let go of its storage, once its saves have run: a
/// log's lock file is then free when `stop()` returns, so the same files
/// can be opened again at once, by this process too, whoever still holds
/// the server or its database (#2921).
///
/// The guard is taken as [`guard_at_stop`] says; without it a task lets
/// go of the storage once the database is free.
///
/// Under the guard each object only queues what it still has to save
/// and stops storing
/// ([`release_storage`](bacnet_objects::durable::DurableWrites::release_storage)). The storage
/// calls left (nothing after the saves `stop()` waited for, as a rule;
/// an image a failure left owing, or a record that landed since) and the
/// close run on the blocking pool with the guard let go. That wait has no
/// limit, as the wait for the saves has none: storage that hangs holds
/// `stop()` up, with the same warnings.
async fn release_storage(db: &Arc<RwLock<ObjectDatabase>>, mut guard_wait: Duration) {
    let Some(mut guard) = guard_at_stop(db, &mut guard_wait).await else {
        release_when_free(db);
        return;
    };
    let releases = take_releases(&mut guard);
    drop(guard);
    finish_releases(db, releases).await;
}

/// The logs `stop()` has to wait for while the database is held: `None`
/// when it can be read and holds no log that keeps records in storage
/// through a lock, so nothing there shuts another opener out and `stop()`
/// does not wait for the application (#2617). A database that cannot be
/// read is taken to hold some. A log without storage counts too: nothing
/// tells the two apart without the write guard.
fn logs_at_stop(db: &Arc<RwLock<ObjectDatabase>>) -> Option<String> {
    let Ok(db) = db.try_read() else {
        return Some(String::from("(the database is write-held)"));
    };
    let logs: Vec<String> = [
        ObjectType::TREND_LOG,
        ObjectType::TREND_LOG_MULTIPLE,
        ObjectType::EVENT_LOG,
    ]
    .into_iter()
    .flat_map(|kind| db.find_by_type(kind))
    .map(|oid| oid.to_string())
    .collect();
    (!logs.is_empty()).then(|| logs.join(", "))
}

/// Warn that `logs` keep their storage past `stop()`.
fn warn_still_held(logs: &str) {
    tracing::warn!(
        logs = %logs,
        "The database is still held at stop(): these logs keep their storage open until \
         it is free, and a log built on the same storage before then is refused"
    );
}

/// Let go of the objects' storage from a task, once the database is free.
/// A runtime that shuts down first drops the task, which is logged; the
/// objects then let go as they drop.
fn release_when_free(db: &Arc<RwLock<ObjectDatabase>>) {
    let db = Arc::clone(db);
    tokio::spawn(async move {
        let mut waiting = crate::command_lists::Waiting(Some(
            "runtime dropped the task letting go of the objects' storage after stop(); \
             each object lets go of its storage when it is dropped",
        ));
        let releases = take_releases(&mut *db.write().await);
        waiting.0 = None;
        finish_releases(&db, releases).await;
        drop(super::drop_database_off_runtime(db));
    });
}

/// Have each object in `db` stop storing, and collect what is left of
/// each one's release. No storage call is made here.
fn take_releases(db: &mut ObjectDatabase) -> Vec<(ObjectIdentifier, StorageRelease)> {
    let mut releases = Vec::new();
    db.for_each_object_mut(|oid, object| {
        if let Some(release) = object
            .durable_writes()
            .and_then(|writes| writes.release_storage())
        {
            releases.push((oid, release));
        }
    });
    releases
}

/// Finish `releases` on the blocking pool: each waits for its object's
/// queued saves and closes its storage. While storage holds that up, warn
/// which objects are still at it, as [`wait_for_saves`] does.
async fn finish_releases(
    db: &Arc<RwLock<ObjectDatabase>>,
    releases: Vec<(ObjectIdentifier, StorageRelease)>,
) {
    if releases.is_empty() {
        return;
    }
    let objects: Vec<String> = releases.iter().map(|(oid, _)| oid.to_string()).collect();
    let mut all = tokio::task::spawn_blocking(move || {
        for (_, release) in releases {
            release.finish();
        }
    });
    let started = tokio::time::Instant::now();
    let mut warn_at = started + SLOW_SAVE_WARNING;
    loop {
        match tokio::time::timeout_at(warn_at, &mut all).await {
            // A pool that is gone, as when the runtime shuts down, ran
            // or dropped the closure: either finishes the releases.
            Ok(_) => return,
            Err(_) => {
                tracing::warn!(
                    objects = %objects.join(", "),
                    waited_secs = started.elapsed().as_secs(),
                    "stop() is still waiting for storage to let go of these objects"
                );
                note_slow_saves(db);
                warn_at += SLOW_SAVE_REPEAT;
            }
        }
    }
}

/// Settle `db`'s objects from a task once the application lets go of it,
/// then have them let go of their storage, as `stop()` does when it gets
/// the guard itself. Nothing waits for the saves of an object that keeps
/// its storage; a runtime that shuts down first drops the task, which is
/// logged, and the objects then put storage back as they drop. The task
/// may outlive every other handle on the database, so it lets go of its
/// own off the runtime (#1513).
fn settle_when_free(db: &Arc<RwLock<ObjectDatabase>>) {
    tracing::info!("The database is held at stop(); staged writes settle once it is free");
    let db = Arc::clone(db);
    tokio::spawn(async move {
        let mut waiting = crate::command_lists::Waiting(Some(
            "runtime dropped the task settling staged writes after stop(); \
             each object puts storage back when it is dropped",
        ));
        let releases = {
            let mut guard = db.write().await;
            settle_all(&mut guard);
            take_releases(&mut guard)
        };
        waiting.0 = None;
        finish_releases(&db, releases).await;
        drop(super::drop_database_off_runtime(db));
    });
}

/// Settle every object's forgotten staged writes: each object that keeps
/// state in storage, with the wait for the saves it still has to run.
fn settle_all(db: &mut ObjectDatabase) -> Vec<(ObjectIdentifier, SaveWait)> {
    let mut waits = Vec::new();
    db.for_each_object_mut(|oid, object| {
        if let Some(wait) = object
            .durable_writes()
            .and_then(|writes| writes.settle_forgotten_writes())
            .filter(|wait| !wait.is_ready())
        {
            waits.push((oid, wait));
        }
    });
    waits
}

/// Wait for `waits` on the blocking pool, as [`saved`] waits for one, so a
/// paused clock stands still. While storage holds the wait up, warn which
/// objects are still saving.
async fn wait_for_saves(db: &Arc<RwLock<ObjectDatabase>>, waits: &[(ObjectIdentifier, SaveWait)]) {
    let blocking: Vec<SaveWait> = waits.iter().map(|(_, wait)| wait.clone()).collect();
    let mut all = tokio::task::spawn_blocking(move || blocking.iter().for_each(SaveWait::block));
    let started = tokio::time::Instant::now();
    let mut warn_at = started + SLOW_SAVE_WARNING;
    loop {
        match tokio::time::timeout_at(warn_at, &mut all).await {
            Ok(Ok(())) => return,
            Ok(Err(_)) => break,
            Err(_) => {
                let saving: Vec<String> = waits
                    .iter()
                    .filter(|(_, wait)| !wait.is_ready())
                    .map(|(oid, _)| oid.to_string())
                    .collect();
                tracing::warn!(
                    objects = %saving.join(", "),
                    waited_secs = started.elapsed().as_secs(),
                    "stop() is still waiting for storage to finish these objects' saves"
                );
                note_slow_saves(db);
                warn_at += SLOW_SAVE_REPEAT;
            }
        }
    }
    // The blocking pool is gone, as when the runtime shuts down: wait here.
    for (_, wait) in waits {
        wait.clone().await;
    }
}

/// Times `stop()` warned that storage held it up, per database (by
/// address), so a test can see the warning.
#[cfg(test)]
static SLOW_SAVE_WARNINGS: std::sync::Mutex<Vec<(usize, usize)>> =
    std::sync::Mutex::new(Vec::new());

/// Note a slow-save warning on `db`. Only tests count it; otherwise this
/// does nothing.
fn note_slow_saves(db: &Arc<RwLock<ObjectDatabase>>) {
    #[cfg(test)]
    {
        let key = Arc::as_ptr(db) as usize;
        let mut counts = SLOW_SAVE_WARNINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match counts.iter_mut().find(|(at, _)| *at == key) {
            Some((_, count)) => *count += 1,
            None => counts.push((key, 1)),
        }
    }
    #[cfg(not(test))]
    let _ = db;
}

/// How many times `stop()` warned that storage held it up on `db`.
#[cfg(test)]
pub(super) fn slow_save_warnings(db: &Arc<RwLock<ObjectDatabase>>) -> usize {
    let key = Arc::as_ptr(db) as usize;
    SLOW_SAVE_WARNINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(at, _)| *at == key)
        .map_or(0, |(_, count)| *count)
}

/// Stage `targets` and wait for their saves without holding the database
/// guard. `targets` come in object order, so two requests never wait on each
/// other.
pub(super) async fn stage(
    db: &Arc<RwLock<ObjectDatabase>>,
    targets: Vec<DurableTarget>,
) -> StagedWrites {
    let mut staged = Vec::new();
    stage_into(db, &targets, &mut staged).await;
    StagedWrites(staged)
}

/// [`stage`]'s steps, each object's wait put in `staged` as soon as the
/// object stages, ahead of the wait for its save.
async fn stage_into(
    db: &Arc<RwLock<ObjectDatabase>>,
    targets: &[DurableTarget],
    staged: &mut Vec<(ObjectIdentifier, SaveWait)>,
) {
    // Each object stages once, with all of the request's changes to it.
    for group in targets.chunk_by(|a, b| a.oid == b.oid) {
        loop {
            let step = {
                let mut guard = db.write().await;
                stage_group(group, &mut guard)
            };
            match step {
                Some(StageStep::Staged(wait)) => {
                    staged.push((group[0].oid, wait.clone()));
                    saved(wait).await;
                    break;
                }
                Some(StageStep::Busy(wait)) => {
                    note_busy(db);
                    let _ = tokio::time::timeout(BUSY_RECHECK, wait).await;
                }
                Some(StageStep::Skip) | None => break,
            }
        }
    }
}

/// [`stage`] for the server's local write (`write_local`, #2493, and the
/// Audit Log purge), whose caller may drop it at any await: what an object
/// stages is held from that moment in a [`HeldStage`], which releases it
/// even then. It runs on a Tokio runtime, as [`stage`] does, and the stage
/// keeps that runtime's handle. The stage counts a release it hands to a
/// task in `releases`, the server's, so `stop()` waits for it (#2495).
pub(super) async fn stage_held(
    db: &Arc<RwLock<ObjectDatabase>>,
    releases: &Arc<StageReleases>,
    targets: Vec<DurableTarget>,
) -> HeldStage {
    let mut held = HeldStage {
        db: Arc::downgrade(db),
        runtime: tokio::runtime::Handle::current(),
        releases: Arc::clone(releases),
        staged: Vec::new(),
    };
    stage_into(db, &targets, &mut held.staged).await;
    // Every save has run. A server's local write asks for the guard next,
    // with no wait in between, so a test can tell when that write, and not
    // one of the server's own tasks, waits for it (#2504).
    #[cfg(test)]
    releases.note_stage_saved();
    held
}

/// What a local write staged. [`release`](Self::release)
/// lets it go under the guard of the write's commit. Dropped first, as when
/// the caller drops the call while a save runs, it releases at once if the
/// guard is free, and otherwise from a task of its own on the runtime it
/// staged on, whatever thread drops it, once the guard is free; either way
/// the object queues the save of what it serves.
///
/// A server counts that task in its [`StageReleases`] until it ends, and
/// `stop()` waits for the count to reach zero before it settles the objects
/// (#2495), so the task never holds the guard as they settle. Limit: the
/// wait lasts at most [`RELEASE_WAIT`](stage_releases::RELEASE_WAIT). A task
/// still waiting then waits behind a guard `stop()` does not own, as when an
/// application holds the database across `stop()`: the objects then settle
/// from a task once it is free, and storage is put back after `stop()`
/// returns. No stage can drop after the wait: an application's local write
/// borrows the server, which `stop()` holds exclusively, and fails before it
/// stages once `stop()` has sealed the server; one whose caller has gone
/// may still wait in a request task (#2772), and a run's write is a request
/// task: both are joined before the wait.
/// The server's pass that expires a forgotten stage takes about 10 s, during
/// which storage leads what the object serves and a later write on it
/// waits. So the stage must not wait out its lifetime.
pub(super) struct HeldStage {
    db: std::sync::Weak<RwLock<ObjectDatabase>>,
    runtime: tokio::runtime::Handle,
    /// The server's count of release tasks.
    releases: Arc<StageReleases>,
    staged: Vec<(ObjectIdentifier, SaveWait)>,
}

impl HeldStage {
    /// Release what was staged, under the guard of the write's commit.
    pub(super) fn release(mut self, db: &mut ObjectDatabase) {
        StagedWrites(std::mem::take(&mut self.staged)).release(db);
    }
}

impl Drop for HeldStage {
    fn drop(&mut self) {
        if self.staged.is_empty() {
            return;
        }
        let Some(db) = self.db.upgrade() else {
            return;
        };
        let staged = StagedWrites(std::mem::take(&mut self.staged));
        // A free guard is taken here, so a write task `stop()` aborts has put
        // storage back by the time `stop()` joins it, and `settle_forgotten`
        // finds nothing of the write's in flight.
        if let Ok(mut guard) = Arc::clone(&db).try_write_owned() {
            staged.release(&mut guard);
            drop(guard);
            drop(super::drop_database_off_runtime(db));
            return;
        }
        // Otherwise a task waits for the guard, counted from before it is
        // spawned so `stop()` waits for it (#2495). A runtime that has shut
        // down drops the task, and with it its place in the count and a
        // stage nothing could still take.
        let release = self.releases.register();
        self.runtime.spawn(async move {
            let mut guard = db.write().await;
            #[cfg(test)]
            stage_releases::gate(&release).await;
            staged.release(&mut guard);
            // This order matters: the place in the count goes last. Dropped
            // while the guard is held, it could wake `stop()` on another
            // thread into a settle that finds the guard taken.
            drop(guard);
            drop(super::drop_database_off_runtime(db));
            drop(release);
        });
    }
}

#[path = "stage_releases.rs"]
pub(super) mod stage_releases;
pub(super) use stage_releases::StageReleases;

#[cfg(test)]
#[path = "held_stage_tests.rs"]
mod held_stage_tests;
