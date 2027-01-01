use super::cov_notify_context::CovNotifyContext;
use super::*;
use crate::command_lists::TakenRuns;
use bacnet_device_core::write::local::LocalCommandSource;
use bacnet_device_core::write::{Applied, WriteCommitObserver, WriteTarget};
use bacnet_objects::access_control::AccessControlInput;
use bacnet_objects::host::CommandRun;
use bacnet_objects::load_control::LoadControlSetting;
use bacnet_objects::traits::not_supported;
use bacnet_types::constructed::BACnetRecipient;
use bacnet_types::enums::Reliability;
use tokio::sync::OwnedRwLockWriteGuard;

#[path = "local_write_finish.rs"]
mod finish;

#[path = "local_write_commit.rs"]
mod commit;

#[path = "local_access_inputs.rs"]
mod access_inputs;

#[path = "local_staging_plans.rs"]
mod staging_plans;

#[path = "local_load_control.rs"]
mod load_control;

#[path = "local_binary_io.rs"]
mod binary_io;
pub(super) use finish::Committed;
pub(super) use finish::local_runtime;

#[cfg(test)]
#[path = "input_present_value_tests.rs"]
mod input_present_value_tests;

#[cfg(test)]
#[path = "binary_io_local_tests.rs"]
mod binary_io_local_tests;

#[cfg(test)]
#[path = "staging_local_writes_tests.rs"]
mod staging_local_writes_tests;

#[cfg(test)]
#[path = "local_array_index_tests.rs"]
mod local_array_index_tests;

#[cfg(test)]
#[path = "local_write_drop_tests.rs"]
mod local_write_drop_tests;

#[cfg(test)]
#[path = "local_index_staged_release_tests.rs"]
mod local_index_staged_release_tests;

/// What a local mutation is, and on whose behalf.
///
/// Inputs and noncommandable Values distinguish application updates from
/// network-equivalent writes, including their Out_Of_Service ownership checks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum LocalWrite<'s> {
    /// A trusted local program performing a network-equivalent property
    /// write, as `source`.
    Property {
        property: PropertyIdentifier,
        array_index: Option<u32>,
        priority: Option<u8>,
        source: LocalCommandSource,
    },
    /// The application supplying a supported object's logical `Present_Value`.
    ApplicationPresentValue,
    /// The application supplying a Loop's measured `Controlled_Variable_Value`.
    ApplicationControlledVariableValue,
    /// The application supplying one sample to an Averaging object.
    ApplicationAveragingSample,
    /// The application reporting an Averaging sample attempt that produced no
    /// value.
    ApplicationAveragingMiss,
    /// The application supplying a Life Safety object's `Tracking_Value`.
    ApplicationTrackingValue,
    /// The application reporting a Program object's `Program_State`.
    ApplicationProgramState,
    /// The application reporting an access-control object's input: an
    /// access event, a credential read or a door's hardware state (#1132).
    ApplicationAccessInput(&'s bacnet_objects::access_control::AccessControlInput),
    /// The application feeding an Accumulator the input pulses it counted
    /// (#2259).
    ApplicationPulses(u64),
    /// The application setting the Reliability it worked out (#2446).
    ApplicationReliability(Reliability),
    /// The application setting a Load Control's Shed_Levels,
    /// Full_Duty_Baseline or State_Description (#2497).
    ApplicationLoadControl(&'s bacnet_objects::load_control::LoadControlSetting),
    /// The application reporting a Binary Input's physical input state, ON
    /// as `true` (#2580).
    ApplicationPhysicalInput(bool),
    /// The application setting a Binary Input's or Output's Polarity
    /// (#2580).
    ApplicationPolarity(bacnet_types::enums::Polarity),
    /// One value of an inbound WriteGroup for a Channel's `Present_Value`, at
    /// the priority the request gave it (Clause 15.11). Under the write guard
    /// the Channel takes it only while its Control_Groups still holds `group`
    /// and its Channel_Number is still `number`; otherwise the write is
    /// skipped and queues nothing. With `inhibit_delay`, the run it queues
    /// loses its delays when Allow_Group_Delay_Inhibit is TRUE at that moment.
    /// It comes from the network: `requester`, the device that sent the
    /// WriteGroup, is the source its Audit record names, with no invoke ID
    /// (#1318).
    WriteGroup {
        group: u32,
        number: u16,
        priority: u8,
        inhibit_delay: bool,
        requester: &'s BACnetRecipient,
    },
}

/// What an application's local write writes: a [`LocalWrite`] that borrows
/// nothing, or an input owned here, so a task of the server's can make the
/// write when the database is busy (#2772).
pub(super) enum LocalInput {
    Write(LocalWrite<'static>),
    AccessControl(AccessControlInput),
    LoadControl(LoadControlSetting),
}

impl LocalInput {
    fn write(&self) -> LocalWrite<'_> {
        match self {
            Self::Write(write) => *write,
            Self::AccessControl(input) => LocalWrite::ApplicationAccessInput(input),
            Self::LoadControl(setting) => LocalWrite::ApplicationLoadControl(setting),
        }
    }
}

impl From<LocalWrite<'static>> for LocalInput {
    fn from(write: LocalWrite<'static>) -> Self {
        Self::Write(write)
    }
}

/// What a write saves before the object takes it: the targets of a durable
/// property write, none for any other.
fn durable_targets<T: TransportPort + 'static>(
    network: &NetworkLayer<T>,
    oid: ObjectIdentifier,
    write: LocalWrite<'_>,
    value: &PropertyValue,
) -> Vec<super::durable_writes::DurableTarget> {
    match write {
        LocalWrite::Property {
            property,
            array_index,
            ..
        } => super::durable_writes::DurableTarget::local(oid, property, array_index, value)
            .into_iter()
            .filter(|target| !target.refused_on(network))
            .collect(),
        _ => Vec::new(),
    }
}

/// The commit's guard, with what the write staged before it. The guard goes
/// first when this is dropped, so the stage lets go at once.
pub(super) type Held = (
    OwnedRwLockWriteGuard<ObjectDatabase>,
    super::durable_writes::HeldStage,
);

impl<T: TransportPort + 'static> BACnetServer<T> {
    /// Arm or rearm a Life Safety object from trusted local application logic.
    ///
    /// This uses the object-internal state channel under the database write
    /// lock. Network WriteProperty and WritePropertyMultiple remain unable to
    /// forge `Operation_Expected`. After the lock is released, an actual
    /// `Operation_Expected` readback change uses the exact Life Safety COV path;
    /// rearming to the current value emits no notification.
    ///
    /// Like [`write_local`](Self::write_local), it must be awaited inside a
    /// Tokio runtime, failing before anything changes outside one. Once the
    /// object holds the operation, the timestamped capture and the COV
    /// fanout the change owes run as a task of their own in the server's
    /// request task set, which this future only waits for, so a caller
    /// dropped then skips none of it (#1520). `stop()` aborts that task with
    /// the other request tasks. A call dropped part way is as
    /// [`write_local`](Self::write_local)'s Cancellation section describes (#2772).
    pub async fn set_life_safety_operation_expected_local(
        &self,
        oid: &ObjectIdentifier,
        operation: LifeSafetyOperation,
    ) -> Result<(), Error> {
        let runtime = local_runtime()?;
        self.active_network()?;
        let oid = *oid;
        let fanout = super::cov_fanout::CovFanout::new(
            &self.local_cov_context(),
            &self.event_suppressions,
            &self.learned_routers,
            &self.device_bindings,
        );
        let tasks = Arc::clone(&self.request_tasks);
        // Owned, so the fanout can take it to a task of its own with no wait
        // between the change and the hand-off.
        let guard = Arc::clone(&self.db).write_owned();
        let change = move |mut db: OwnedRwLockWriteGuard<ObjectDatabase>| -> Result<_, Error> {
            let mut commit = crate::committed_cov::BackgroundCommit::new();
            commit.before_change(&db, oid);
            let object = db.get_mut(&oid).ok_or(Error::protocol(
                ErrorClass::OBJECT,
                ErrorCode::UNKNOWN_OBJECT,
            ))?;
            object
                .life_safety()
                .ok_or_else(not_supported)?
                .set_life_safety_operation_expected(operation)?;
            // Only a Life Safety Point or Zone reports the change. Another
            // object whose setter takes the operation owes no COV, as before
            // (#1520).
            if bacnet_device_core::cov::life_safety::is_life_safety_object(oid) {
                commit.changed(oid);
            }
            Ok(tasks.finish_in_task(&runtime, async move {
                // Under the change's guard: the transition it causes (#2535;
                // the built-in Life Safety objects report none), the
                // database, then the COV table. The fanout waits for its
                // notifications, capped.
                let mut settle = super::event_send::Settle::default();
                let committed = {
                    let delivery = || fanout.event_delivery();
                    let mut transition =
                        super::event_notifications::committing(delivery, &mut settle);
                    let (database, table) = (&fanout.db, &fanout.cov_table);
                    commit
                        .finish(database, &mut db, table, &mut transition)
                        .await
                };
                drop(db);
                let delivery = fanout.event_delivery();
                let (timeout_ms, transactions) = (
                    delivery.retry_timeout_ms,
                    delivery.notification_transactions,
                );
                super::event_send::settled(settle.into_wait(), timeout_ms, transactions).await;
                fanout.fire(&committed).await;
            }))
        };
        let finish = self
            .request_tasks
            .for_caller(guard, change)
            .await
            // `None`: no change; its runtime dropped the task before it took its locks.
            .unwrap_or_else(|| Err(crate::server::broadcaster::stopped()))?;
        finish.await
    }

    /// Write a property on a local object and fire the same post-write COV
    /// and event notifications that a network [`WriteProperty`] does. When target
    /// Audit reporting is configured, the same observer records eligible local
    /// writes with local Device provenance and no invoke ID; Device recipient
    /// changes retain their sole old/new pair owner. Eligible actual AV/BV Audit
    /// policy changes reserve immediate delivery before assignment; unavailable
    /// resources return SERVICES/SERVICE_REQUEST_DENIED without a policy change.
    ///
    /// This is the server-owned local-mutation entry point: it performs the
    /// write under the database lock — routing `OBJECT_NAME` through the name
    /// uniqueness check and index refresh, exactly like the network handler —
    /// then releases the lock and runs the COV/event trigger path so a
    /// subscription observes a local mutation just as it would a network one.
    /// `source` explicitly selects the Device or an existing initiating object.
    /// Tracked commands require the identity's Device object to be present;
    /// that Device, not a lower-instance one added later (#2227), retains
    /// correction ownership regardless of the local initiator. Unrelated
    /// properties preserve their behavior without a usable command origin.
    /// Low-level object setters deliberately bypass this notification owner.
    ///
    /// A NULL to a property that isn't commandable and has no NULL in its
    /// datatype succeeds and changes nothing, as over the network (#1396):
    /// Audit records it, and no COV, event or Schedule work follows it.
    ///
    /// An array index is checked first, as the WriteProperty handler checks
    /// it (#1426): UNKNOWN_PROPERTY for a property the object doesn't hold,
    /// PROPERTY_IS_NOT_AN_ARRAY for one that isn't an array. Neither the
    /// object nor Audit sees such a write. The writes a Command or Channel
    /// run makes here get the same check.
    ///
    /// # Cancellation
    ///
    /// A local call never waits for a lock in its caller's task (#2772).
    /// This holds for every `*_local` call, [`set_clock_zone`](Self::set_clock_zone),
    /// [`purge_audit_log`](Self::purge_audit_log),
    /// [`generate_pics`](Self::generate_pics) and
    /// [`remove_peer_subscriptions`](Self::remove_peer_subscriptions), and
    /// for the ticks an application makes without a server,
    /// [`tick_schedules`](crate::schedule::tick_schedules) and
    /// [`poll_trend_logs`](crate::trend_log::poll_trend_logs), whose task
    /// runs on the runtime they are polled on (#2781). When
    /// what it needs is busy, the database, the COV table or a save, a task in
    /// the server's request task set waits for it, keeping the call's place
    /// in each queue, makes the call's change and hands back the result,
    /// and the future waits for that task. A caller that polls the future
    /// once and then leaves it unpolled holds up no request. A call dropped
    /// before its task holds its locks makes no change: the task looks for
    /// its caller with them held, and otherwise ends. A call dropped after
    /// that may still make its change, as it is dropped or before it would
    /// have polled the answer, and the drop does not say which: read back
    /// what it changes to know.
    ///
    /// A property the object saves before it serves (a Device's Description,
    /// say) is staged first, with the guard dropped while the save runs.
    /// Dropped then, or while waiting for the guard to commit, the write
    /// lets go of the stage when its task next runs and sees the call gone,
    /// not inside the drop, so a `try_read` or `try_write` on the
    /// [`database`](Self::database) at once after the drop can find the
    /// guard still queued for. The task lets go at once if the guard is
    /// free, and otherwise from a task of its own on the runtime it ran on
    /// as soon as the guard is free: the object keeps serving its old value
    /// and queues the save of that value, so storage agrees with it, and
    /// the next write on the object is not held up. Nothing waits for the
    /// stage's lifetime to run out, as long as the runtime keeps running.
    /// The writes a
    /// Command, Channel or Timer run makes hold their stage the same way, so
    /// a run task that panics or that `stop()` aborts mid-save lets go of it
    /// at once too. Once the write has committed, the work it owes (the
    /// event pass, the COV fanout, a re-evaluated Schedule's target fanout,
    /// a Staging plan, and the Command or Channel runs it started) runs as a
    /// task of its own in
    /// the server's request task set, which this future only waits for, so
    /// dropping the future skips none of it (#1367): subscribers hear of the
    /// change, and a run ends as it would have, reported to its property
    /// subscribers. `stop()` aborts that task with the other request tasks,
    /// as it does a request handler: what it hadn't sent by then is not
    /// sent, and a run it hadn't started ends as if none of its writes were
    /// made (#1324), In_Process FALSE with each command unsuccessful, or
    /// Write_Status FAILED. The call still returns `Ok(())` then: the write
    /// was made. A panic in that work is raised again in the caller, as it
    /// would be were the work done in place.
    ///
    /// The future must be awaited inside a Tokio runtime, which the task is
    /// spawned onto: outside one it fails with [`Error::Unsupported`] before
    /// anything is written.
    ///
    /// [`WriteProperty`]: bacnet_services::write_property::WritePropertyRequest
    pub async fn write_local(
        &self,
        oid: &ObjectIdentifier,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: PropertyValue,
        priority: Option<u8>,
        source: LocalCommandSource,
    ) -> Result<(), Error> {
        self.write_local_as(
            oid,
            LocalWrite::Property {
                property,
                array_index,
                priority,
                source,
            },
            value,
        )
        .await
    }

    /// Supply a supported object's logical `Present_Value` from Rust application code.
    ///
    /// Analog, Binary and Multi-state Inputs, noncommandable Values, Loop
    /// (the control algorithm's output) and Life Safety Point and Zone opt in.
    /// Binary Input values are logical INACTIVE/ACTIVE states after Polarity,
    /// not raw physical states: a raw state goes through
    /// [`BACnetServer::set_physical_input_local`]. The update runs the existing post-write
    /// intrinsic-event and COV processing after the database lock is released;
    /// configured delays and distribution policy still control delivery, and a
    /// COV_Increment still filters Present_Value reports.
    ///
    /// While `Out_Of_Service` is TRUE a client may be simulating the value,
    /// so Present_Value doesn't move. An Input takes the update and keeps the
    /// latest one: nothing is reported then, and the write that returns the
    /// object to service makes Present_Value that value, with the event and
    /// COV processing any write gets (#3156). An Input the application never
    /// gave a value returns with the one the client left. The clauses leave
    /// this to the device. The supported Values and the Loop refuse the
    /// update with PROPERTY / WRITE_ACCESS_DENIED: their clauses only ask
    /// that Present_Value not follow it (12.4.9 and 12.17.9, say), and the
    /// refusal is this stack's choice. NULL is an invalid application value.
    /// Other object families fail closed; use
    /// [`BACnetServer::write_local`] for network-equivalent writes and sourced
    /// commands on commandable objects. The Python binding exposes this as
    /// `BACnetServer.set_present_value_local`. A noncommandable Value that
    /// tracks its source (`set_value_source_tracking`, #1552) then publishes
    /// this server's Device as Value_Source, as Clause 19.5 asks of a write
    /// the local device makes.
    ///
    /// A Life Safety Point or Zone takes an Enumerated BACnetLifeSafetyState,
    /// a standard value or one from 256 to 65535, in or out of service, since
    /// clients never write its Present_Value. The update leaves
    /// Tracking_Value, Silenced and Operation_Expected alone, so any latching
    /// until reset is the application's (see
    /// [`BACnetServer::set_tracking_value_local`]). A change notifies
    /// SubscribeCOV and Present_Value property subscribers through the Life
    /// Safety COV path. The built-in objects run no intrinsic reporting, so
    /// the post-write event pass raises nothing for them.
    ///
    /// Like [`write_local`](Self::write_local), it must be awaited inside a
    /// Tokio runtime, failing before anything is written outside one, and a
    /// caller dropped once the write has committed skips none of the work
    /// the write owes (#1367).
    /// A call dropped part way is as [`write_local`](Self::write_local)'s Cancellation section
    /// describes (#2772).
    pub async fn set_present_value_local(
        &self,
        oid: &ObjectIdentifier,
        value: PropertyValue,
    ) -> Result<(), Error> {
        self.write_local_as(oid, LocalWrite::ApplicationPresentValue, value)
            .await
    }

    /// Supply a Loop's measured `Controlled_Variable_Value` from the
    /// application that runs its control algorithm.
    ///
    /// The value is a finite REAL: another datatype fails with PROPERTY /
    /// INVALID_DATA_TYPE and NaN or an infinity with PROPERTY /
    /// VALUE_OUT_OF_RANGE. An unknown object fails with OBJECT /
    /// UNKNOWN_OBJECT and any object other than a Loop with OBJECT /
    /// OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED, the same errors as
    /// [`BACnetServer::set_present_value_local`]. Unlike Present_Value it is
    /// accepted while `Out_Of_Service` is TRUE, because Out_Of_Service
    /// decouples only the output and Reliability from the algorithm.
    ///
    /// The update runs the same post-write COV processing as
    /// `set_present_value_local` once the database lock is released. A
    /// SubscribeCOVProperty on `Controlled_Variable_Value` is notified of the
    /// change; a SubscribeCOV on the Loop is not, since the Loop's COV report
    /// carries this value without being triggered by it, so its next report
    /// carries the new value. The property stays read-only over the network.
    ///
    /// Like [`write_local`](Self::write_local), it must be awaited inside a
    /// Tokio runtime, failing before anything is written outside one, and a
    /// caller dropped once the write has committed skips none of the work
    /// the write owes (#1367).
    /// A call dropped part way is as [`write_local`](Self::write_local)'s Cancellation section
    /// describes (#2772).
    pub async fn set_controlled_variable_value_local(
        &self,
        oid: &ObjectIdentifier,
        value: PropertyValue,
    ) -> Result<(), Error> {
        self.write_local_as(oid, LocalWrite::ApplicationControlledVariableValue, value)
            .await
    }

    /// Record one sample for an Averaging object, taken by the application.
    ///
    /// The server samples an object that holds an `Object_Property_Reference`
    /// itself, every Window_Interval / Window_Samples seconds (#1144). For an
    /// object without one, the application samples whatever it averages,
    /// spacing its readings that far apart, and passes each result here. On an
    /// object the server samples, a call is one more attempt in the window
    /// and doesn't move the server's schedule. A value may be
    /// a BOOLEAN (FALSE and TRUE count as 0 and 1), Signed, Unsigned,
    /// Enumerated or finite REAL; the object keeps its statistics in REAL
    /// (Clause 12.5). `None` records an attempt that produced no value, such
    /// as a failed read: it counts toward Attempted_Samples but not
    /// Valid_Samples. Another datatype, Double included, fails with PROPERTY /
    /// INVALID_DATA_TYPE and NaN or an infinity with PROPERTY /
    /// VALUE_OUT_OF_RANGE, and a refused sample counts as neither attempted
    /// nor valid. An unknown object fails with OBJECT / UNKNOWN_OBJECT and any
    /// object other than an Averaging object with OBJECT /
    /// OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED, as with
    /// [`BACnetServer::set_present_value_local`].
    ///
    /// Each call fills the next slot of the object's window, dropping the
    /// oldest once Window_Samples are held, and Minimum_Value, Maximum_Value,
    /// Average_Value, Attempted_Samples and Valid_Samples change together
    /// under the database lock; the server's COV processing runs once the
    /// lock is released. Averaging has no Table 13-1 row, so SubscribeCOV on
    /// it is refused, but SubscribeCOVProperty and
    /// SubscribeCOVPropertyMultiple are admitted: a numeric property is
    /// reported when it moves by the subscription's COV increment, or on any
    /// change when the subscription gives none (Table 13-1a). A move to or
    /// from the NaN or infinite value of an empty window is always reported,
    /// and staying at it never is. The report has no Status_Flags because the
    /// object has none. The Python binding exposes this as
    /// `BACnetServer.add_averaging_sample_local`.
    ///
    /// Like [`write_local`](Self::write_local), it must be awaited inside a
    /// Tokio runtime, failing before anything is written outside one, and a
    /// caller dropped once the write has committed skips none of the work
    /// the write owes (#1367).
    /// A call dropped part way is as [`write_local`](Self::write_local)'s Cancellation section
    /// describes (#2772).
    pub async fn add_averaging_sample_local(
        &self,
        oid: &ObjectIdentifier,
        sample: Option<PropertyValue>,
    ) -> Result<(), Error> {
        match sample {
            Some(value) => {
                self.write_local_as(oid, LocalWrite::ApplicationAveragingSample, value)
                    .await
            }
            None => {
                self.write_local_as(
                    oid,
                    LocalWrite::ApplicationAveragingMiss,
                    PropertyValue::Null,
                )
                .await
            }
        }
    }

    /// Supply a Life Safety Point's or Zone's `Tracking_Value`, the live state
    /// the application derived, while the server holds the object.
    ///
    /// The value is an Enumerated naming a standard BACnetLifeSafetyState or
    /// one from the proprietary range 256..=65535. A reserved or larger number
    /// fails with PROPERTY / VALUE_OUT_OF_RANGE and another datatype with
    /// PROPERTY / INVALID_DATA_TYPE. An unknown object fails with OBJECT /
    /// UNKNOWN_OBJECT and any object other than a Life Safety Point or Zone
    /// with OBJECT / OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED, as with
    /// [`BACnetServer::set_present_value_local`]. Present_Value, Silenced and
    /// Operation_Expected are left as they are: the object derives nothing
    /// from Tracking_Value.
    ///
    /// While `Out_Of_Service` is TRUE the value replaces the one set aside for
    /// the return to service, and a client's simulated Tracking_Value keeps
    /// being served (#1108); the return to service then serves the latest
    /// application value and notifies its subscribers. In service, a change
    /// reaches SubscribeCOVProperty and SubscribeCOVPropertyMultiple
    /// subscribers of Tracking_Value through the Life Safety COV path once the
    /// database lock is released; whole-object SubscribeCOV reports don't
    /// carry it. The property stays read-only over the network in service.
    /// The Python binding exposes this as `BACnetServer.set_tracking_value_local`.
    ///
    /// Like [`write_local`](Self::write_local), it must be awaited inside a
    /// Tokio runtime, failing before anything is written outside one, and a
    /// caller dropped once the write has committed skips none of the work
    /// the write owes (#1367).
    /// A call dropped part way is as [`write_local`](Self::write_local)'s Cancellation section
    /// describes (#2772).
    pub async fn set_tracking_value_local(
        &self,
        oid: &ObjectIdentifier,
        value: PropertyValue,
    ) -> Result<(), Error> {
        self.write_local_as(oid, LocalWrite::ApplicationTrackingValue, value)
            .await
    }

    /// Feed an Accumulator the input pulses its meter produced since the
    /// last call, counted by the application (#2259).
    ///
    /// In service the pulses step Present_Value, through Prescale's ratio
    /// when the object has one, rolling over modulo Max_Pres_Value + 1. They
    /// also count toward Pulse_Rate: once Limit_Monitoring_Interval is set,
    /// the server's monotonic task closes a window at the end of each
    /// interval and Pulse_Rate becomes that window's count. While
    /// `Out_Of_Service` is TRUE, Present_Value holds and Pulse_Rate keeps
    /// the value a client wrote: the pulses still fill the rate window, but
    /// Present_Value drops them rather than catching up later. An unknown
    /// object fails with OBJECT / UNKNOWN_OBJECT and any object other than
    /// an Accumulator with OBJECT / OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED,
    /// as with [`BACnetServer::set_present_value_local`].
    ///
    /// A change to Present_Value goes through the same post-write COV and
    /// event processing as `set_present_value_local` once the database
    /// lock is released, and a window that changes Pulse_Rate reports it to
    /// its property subscribers from the monotonic task. The Python binding
    /// exposes this as `BACnetServer.add_pulses_local`.
    ///
    /// Like [`write_local`](Self::write_local), it must be awaited inside a
    /// Tokio runtime, failing before anything is written outside one, and a
    /// caller dropped once the write has committed skips none of the work
    /// the write owes (#1367).
    /// A call dropped part way is as [`write_local`](Self::write_local)'s Cancellation section
    /// describes (#2772).
    pub async fn add_pulses_local(&self, oid: &ObjectIdentifier, pulses: u64) -> Result<(), Error> {
        self.write_local_as(
            oid,
            LocalWrite::ApplicationPulses(pulses),
            PropertyValue::Null,
        )
        .await
    }

    /// Set the Reliability the application works out for an object, such
    /// as NO_SENSOR when its hardware reports a missing sensor (#2446).
    ///
    /// The object's `ReliabilityEval` takes it: the analog, binary and
    /// multi-state Inputs, Outputs and Values, the Integer Value, Loop,
    /// Schedule, Life Safety Point and Zone, Access Zone, Credential Data
    /// Input and Accumulator among the built-in objects. They refuse it with
    /// PROPERTY / WRITE_ACCESS_DENIED while `Out_Of_Service` is TRUE, when a
    /// client's simulated Reliability is in force, and while
    /// Reliability_Evaluation_Inhibit is TRUE where they have it, and a
    /// value outside BACnetReliability with PROPERTY / VALUE_OUT_OF_RANGE.
    /// An unknown object fails with OBJECT / UNKNOWN_OBJECT and one that
    /// takes no Reliability with OBJECT / OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED,
    /// as with [`BACnetServer::set_present_value_local`]. The value stays
    /// until the application sets another: the object's own evaluation
    /// doesn't clear it.
    ///
    /// Status_Flags' FAULT follows Reliability, so a change goes through
    /// the same post-write event and COV processing as
    /// `set_present_value_local` once the database lock is released, and a
    /// subscriber hears of it. Like the other `*_local` inputs it is not
    /// audited.
    ///
    /// Like [`write_local`](Self::write_local), it must be awaited inside a
    /// Tokio runtime, failing before anything is written outside one, and a
    /// caller dropped once the write has committed skips none of the work
    /// the write owes (#1367).
    /// A call dropped part way is as [`write_local`](Self::write_local)'s Cancellation section
    /// describes (#2772).
    pub async fn set_reliability_local(
        &self,
        oid: &ObjectIdentifier,
        reliability: Reliability,
    ) -> Result<(), Error> {
        self.write_local_as(
            oid,
            LocalWrite::ApplicationReliability(reliability),
            PropertyValue::Null,
        )
        .await
    }

    /// Report a Program object's `Program_State`, the state of the process
    /// the application runs, while the server holds the object.
    ///
    /// Program_State is read-only on the network (Clause 12.22.4), so
    /// [`write_local`](Self::write_local) refuses it too, with PROPERTY /
    /// WRITE_ACCESS_DENIED; this is the application's route. A client asks
    /// for a change through Program_Change, which the application reads and
    /// carries out. The value is an Enumerated BACnetProgramState from IDLE
    /// (0) to UNLOADING (5): a larger number fails with PROPERTY /
    /// VALUE_OUT_OF_RANGE and another datatype with PROPERTY /
    /// INVALID_DATA_TYPE. An unknown object fails with OBJECT /
    /// UNKNOWN_OBJECT and any object other than a Program with OBJECT /
    /// OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED, as with
    /// [`BACnetServer::set_present_value_local`]. It is taken in or out of
    /// service (#2258). The Python binding exposes this as
    /// `BACnetServer.set_program_state_local`.
    ///
    /// Like [`write_local`](Self::write_local), it must be awaited inside a
    /// Tokio runtime, failing before anything is written outside one, and a
    /// caller dropped once the write has committed skips none of the work
    /// the write owes (#1367).
    /// A call dropped part way is as [`write_local`](Self::write_local)'s Cancellation section
    /// describes (#2772).
    pub async fn set_program_state_local(
        &self,
        oid: &ObjectIdentifier,
        value: PropertyValue,
    ) -> Result<(), Error> {
        self.write_local_as(oid, LocalWrite::ApplicationProgramState, value)
            .await
    }

    /// Commit the write, then hand what it owes to a task of its own in the
    /// request task set and wait for that task (#1367). The commit holds the
    /// database guard to the hand-off with no wait in between, so a caller
    /// dropped once the write has committed leaves the task running: its
    /// event pass, COV fanout, Schedule fanout, Staging plan and runs all go
    /// ahead. `stop()` aborts the task with the other request tasks. With
    /// no Tokio runtime to run that task on, nothing is written.
    ///
    /// The stage and the commit's guard are waited for in the caller's task
    /// only while nothing is in the way; otherwise a task of the server's
    /// waits for them and commits (#2772), so a caller that stops polling
    /// holds up no request.
    async fn write_local_as(
        &self,
        oid: &ObjectIdentifier,
        write: impl Into<LocalInput>,
        value: PropertyValue,
    ) -> Result<(), Error> {
        let runtime = local_runtime()?;
        let network = self.active_network()?;
        let (oid, write) = (*oid, write.into());
        let durable = durable_targets(network, oid, write.write(), &value);
        let runner = super::command_runs::CommandRunner::for_server(self);
        let tasks = Arc::clone(&self.request_tasks);
        let take = async move {
            let held = runner.writer().take(durable).await;
            (held, runner)
        };
        let commit =
            move |((db, staged), runner): (Held, super::command_runs::CommandRunner<T>)| {
                let writer = runner.writer();
                let Some(committed) =
                    writer.commit_held(db, staged, &oid, write.write(), value, None)?
                else {
                    return Ok(None);
                };
                // A closed set (the server is stopping) drops the task, and with
                // it the guard and the runs, which then end unsuccessful (#1324).
                Ok(Some(tasks.finish_in_task(&runtime, async move {
                    let runs = runner.writer().finish(committed).await;
                    if !runs.is_empty() {
                        runner.start(runs);
                    }
                })))
            };
        let finish = self
            .request_tasks
            .for_caller(take, commit)
            .await
            // `None`: no change; its runtime dropped the task before it committed.
            .unwrap_or_else(|| Err(crate::server::broadcaster::stopped()))?;
        match finish {
            Some(finish) => finish.await,
            None => Ok(()),
        }
    }

    /// Borrow the handles a local write uses, once the caller has checked
    /// that the network is still active.
    pub(super) fn local_writer(&self) -> LocalWriter<'_, T> {
        LocalWriter {
            db: &self.db,
            network: self
                .network
                .as_ref()
                .expect("running local mutation owns network"),
            cov_table: &self.cov_table,
            cov_in_flight: &self.cov_in_flight,
            notification_transactions: &self.notification_transactions,
            comm_state: &self.comm_state,
            learned_routers: &self.learned_routers,
            device_bindings: &self.device_bindings,
            event_suppressions: &self.event_suppressions,
            config: &self.config,
            stage_releases: self.request_tasks.stage_releases(),
        }
    }

    /// Borrow the COV notification handles for a local mutation.
    pub(in crate::server) fn local_cov_context(&self) -> CovNotifyContext<'_, T> {
        self.local_writer().cov_context()
    }

    /// Borrow the EventNotification handles for a local mutation.
    #[cfg(test)]
    pub(in crate::server) fn local_event_delivery(&self) -> EventDelivery<'_, T> {
        self.local_writer().event_delivery()
    }
}

/// The handles one local write borrows: the mutation under the database
/// guard, then the event, COV and Staging work it owes once the guard is
/// dropped. `write_local` writes through it, and so does each write of a
/// Command object's run (Clause 12.10).
pub(super) struct LocalWriter<'a, T: TransportPort + 'static> {
    pub(super) db: &'a Arc<RwLock<ObjectDatabase>>,
    pub(super) network: &'a Arc<NetworkLayer<T>>,
    pub(super) cov_table: &'a Arc<RwLock<CovSubscriptionTable>>,
    pub(super) cov_in_flight: &'a Arc<Semaphore>,
    pub(super) notification_transactions: &'a Arc<NotificationTransactions>,
    pub(super) comm_state: &'a Arc<CommState>,
    pub(super) learned_routers: &'a Arc<RouterLearning>,
    pub(super) device_bindings: &'a Arc<RwLock<DeviceBindingTable>>,
    pub(super) event_suppressions: &'a Arc<super::event_suppression::EventSuppressions>,
    /// The server's config, which a run's task shares rather than copies
    /// (#1521).
    pub(super) config: &'a Arc<ServerConfig>,
    /// The count `stop()` waits on of tasks releasing a dropped write's
    /// stage (#2495).
    pub(super) stage_releases: &'a Arc<super::durable_writes::StageReleases>,
}

impl<'a, T: TransportPort + 'static> LocalWriter<'a, T> {
    /// The COV notification view of these handles.
    pub(super) fn cov_context(&self) -> CovNotifyContext<'a, T> {
        CovNotifyContext {
            db: self.db,
            network: self.network,
            cov_table: self.cov_table,
            cov_in_flight: self.cov_in_flight,
            notification_transactions: self.notification_transactions,
            comm_state: self.comm_state,
            config: self.config,
        }
    }

    /// The EventNotification delivery view of these handles.
    pub(super) fn event_delivery(&self) -> EventDelivery<'a, T> {
        EventDelivery {
            db: self.db,
            network: self.network,
            comm_state: self.comm_state,
            learned_routers: self.learned_routers,
            notification_transactions: self.notification_transactions,
            device_bindings: self.device_bindings,
            suppressions: self.event_suppressions,
            retry_timeout_ms: self.config.cov_retry_timeout_ms,
            local_apdu_capacity: u32::from(self.config.device.max_apdu_length()),
            device: crate::local_device::initiating_device(&self.config.device),
        }
    }

    /// Make one local write and the post-write work it owes. Returns the
    /// Command and Channel runs it queued, directly or through a Schedule it
    /// changed, for the caller to start. They are taken under the write's
    /// guard and held in a [`TakenRuns`] until then, so dropping this future
    /// part way, after the commit, ends them rather than leaving their
    /// objects busy (#1324). `write_local` runs the two halves itself, the
    /// second as a task of its own (#1367).
    pub(super) async fn write(
        &self,
        oid: &ObjectIdentifier,
        write: LocalWrite<'_>,
        value: PropertyValue,
    ) -> Result<TakenRuns, Error> {
        match self.commit(oid, write, value).await? {
            Some(committed) => Ok(self.finish(committed).await),
            None => Ok(TakenRuns::default()),
        }
    }

    /// [`Self::write`] on behalf of a Command, Channel or Timer run; the
    /// caller names the run's object as the write's source. Made only while `run` is still
    /// its object's current run, checked under the guard that commits the
    /// write (#2265). A run whose object was deleted, replaced or written
    /// again since gets [`stale_run`](crate::command_lists::stale_run) and
    /// writes nothing.
    pub(super) async fn write_for_run(
        &self,
        oid: &ObjectIdentifier,
        write: LocalWrite<'_>,
        value: PropertyValue,
        run: &CommandRun,
    ) -> Result<TakenRuns, Error> {
        match self.commit_checked(oid, write, value, Some(run)).await? {
            Some(committed) => Ok(self.finish(committed).await),
            None => Ok(TakenRuns::default()),
        }
    }

    /// The first half of [`Self::write`]: the checks and the commit, under a
    /// database guard it keeps. `None` for a write that changed nothing and
    /// owes nothing more; otherwise the guard and what the write owes, for
    /// [`Self::finish`]. Nothing here waits once the object has the value,
    /// so a caller dropped before this returns made no change.
    pub(super) async fn commit(
        &self,
        oid: &ObjectIdentifier,
        write: LocalWrite<'_>,
        value: PropertyValue,
    ) -> Result<Option<Committed>, Error> {
        self.commit_checked(oid, write, value, None).await
    }

    /// [`Self::commit`], refused with
    /// [`stale_run`](crate::command_lists::stale_run) under its guard when
    /// `run` is given and no longer current.
    async fn commit_checked(
        &self,
        oid: &ObjectIdentifier,
        write: LocalWrite<'_>,
        value: PropertyValue,
        run: Option<&CommandRun>,
    ) -> Result<Option<Committed>, Error> {
        let (db, staged) = self
            .take(durable_targets(self.network, *oid, write, &value))
            .await;
        self.commit_held(db, staged, oid, write, value, run)
    }

    /// The waits a write makes before it commits: what the object saves
    /// first (`durable`), staged and saved without the guard, then the
    /// commit's guard.
    pub(super) async fn take(&self, durable: Vec<super::durable_writes::DurableTarget>) -> Held {
        // Held: a caller dropped at an await below releases the stage at
        // once, from a task of its own, instead of leaving it to expire
        // (#2493).
        let staged = super::durable_writes::stage_held(self.db, self.stage_releases, durable).await;
        // Owned, so the rest of the write can take it to a task of its own
        // with no wait between the commit and the hand-off (#1367).
        (Arc::clone(self.db).write_owned().await, staged)
    }

    /// [`Self::commit_checked`]'s commit, under `db`, the guard
    /// [`Self::take`] waited for, once `staged` has saved. Nothing here
    /// waits.
    pub(super) fn commit_held(
        &self,
        mut db: OwnedRwLockWriteGuard<ObjectDatabase>,
        staged: super::durable_writes::HeldStage,
        oid: &ObjectIdentifier,
        write: LocalWrite<'_>,
        value: PropertyValue,
        run: Option<&CommandRun>,
    ) -> Result<Option<Committed>, Error> {
        let life_safety = bacnet_device_core::cov::life_safety::is_life_safety_object(*oid);
        if run.is_some_and(|run| !crate::command_lists::is_current(&db, run)) {
            staged.release(&mut db);
            return Err(crate::command_lists::stale_run());
        }
        let snapshots =
            bacnet_device_core::cov::life_safety::LifeSafetyCovSnapshots::capture_oid(&db, *oid);
        let group_skips_delays = if let LocalWrite::WriteGroup {
            group,
            number,
            priority,
            inhibit_delay,
            requester,
        } = write
        {
            let Some(object) = db.get(oid) else {
                // Nothing reached the object: what was staged goes back.
                staged.release(&mut db);
                return Err(Error::protocol(
                    ErrorClass::OBJECT,
                    ErrorCode::UNKNOWN_OBJECT,
                ));
            };
            // A WriteGroup was planned under an earlier guard; the Channel
            // may have left the group or changed number since.
            if !super::write_group::qualifies(object, group, number) {
                debug!(
                    channel = %oid,
                    group,
                    number,
                    "WriteGroup skips a Channel no longer in the group with that number"
                );
                return Ok(None);
            }
            let skips_delays = inhibit_delay && super::write_group::allows_delay_inhibit(object);
            // Audited as the WriteProperty of the Channel's Present_Value
            // it amounts to, from the device that sent the WriteGroup.
            let mut audit = audit_reporter::WriteAudit::requested_by(
                self.config,
                self.network,
                self.notification_transactions,
                requester.clone(),
                None,
            );
            let encoded = audit_reporter::small_value(&value).unwrap_or_default();
            audit.before(
                &db,
                WriteTarget {
                    oid: *oid,
                    property: PropertyIdentifier::PRESENT_VALUE,
                    array_index: None,
                    priority: Some(priority),
                    value: &encoded,
                },
            );
            let result = db
                .get_mut(oid)
                .expect("existence checked above")
                .write_property(
                    PropertyIdentifier::PRESENT_VALUE,
                    None,
                    value,
                    Some(priority),
                );
            staged.release(&mut db);
            if let Err(error) = result {
                audit.failed(&mut db, &error);
                return Err(error);
            }
            audit.committed(&mut db);
            skips_delays
        } else {
            // Everything else is bacnet-device-core's local write (#2446).
            // A NULL the property left as it was succeeds unchanged
            // (`bacnet_device_core::write::relinquish`), with no
            // post-write work, since nothing changed.
            match self.commit_local(&mut db, oid, write, value, staged)? {
                Applied::Written => false,
                Applied::Unchanged => return Ok(None),
            }
        };
        let staging_plans =
            BACnetServer::<T>::take_staging_plans(&mut db, std::slice::from_ref(oid));
        let mut command_runs = TakenRuns::take(self.db, &mut db, std::slice::from_ref(oid));
        if group_skips_delays {
            super::write_group::skip_delays(&mut command_runs, *oid);
        }
        let changes = snapshots.changes(&db, std::slice::from_ref(oid));
        Ok(Some(Committed {
            db,
            oid: *oid,
            life_safety,
            changes,
            staging_plans,
            command_runs,
        }))
    }
}
