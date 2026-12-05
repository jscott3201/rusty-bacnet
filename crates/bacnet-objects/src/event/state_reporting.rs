//! CHANGE_OF_STATE intrinsic reporting on an enumerated value the object
//! works out when asked, rather than one it stores (#1305).
//!
//! Binary and multi-state objects watch a stored Present_Value, and
//! `impl_builtin_intrinsic_reporting!` reads their fields directly. An Access
//! Zone watches Occupancy_State, derived on each read from the count, the
//! limits and Occupancy_Count_Enable (Clause 12.32.6), so there is no field
//! to read. [`ChangeOfStateReporting`] keeps everything such an object needs
//! for intrinsic reporting in one place:
//!
//! - the CHANGE_OF_STATE detector (Clause 13.3.2), whose Alarm_Values hold
//!   members of the watched enumeration other than its NORMAL state
//!   ([`ListedStates`]);
//! - the history behind Event_Time_Stamps and Event_Message_Texts;
//! - Event_Detection_Enable.
//!
//! It serves and takes the event rows itself, and
//! [`impl_change_of_state_reporting!`] wires the object's
//! [`EventReporting`](crate::traits::EventReporting) to it,
//! asking the object for the watched value and its Reliability each time the
//! server evaluates or ticks. An object adopts it in three steps:
//!
//! 1. hold a `ChangeOfStateReporting`, built with the [`ListedStates`] of its
//!    enumeration;
//! 2. offer each read and write to [`ChangeOfStateReporting::read`] and
//!    [`ChangeOfStateReporting::write`], and take Event_State (and so the
//!    IN_ALARM flag) from [`ChangeOfStateReporting::event_state`];
//! 3. invoke the macro with the object's type, the field and two `&self`
//!    methods returning the watched value and the Reliability served, and
//!    lend the capability with `crate::traits::lend_event_reporting!()`.
//!
//! The server's notification payload is told separately which property an
//! object type watches and which BACnetPropertyStates choice carries it.

use crate::prelude::*;
use bacnet_time::Instant;
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::enums::{ErrorClass, ErrorCode, EventState, PropertyIdentifier, Reliability};
use bacnet_types::error::Error;
use bacnet_types::primitives::{BACnetTimeStamp, PropertyValue};

use super::history::{EventHistory, EventTransitionState};
use super::options::ReportingOptions;
use super::{
    ChangeOfStateDetector, EnrollmentSummaryCapability, EventStateChange, EventTransitionCommit,
    EventTransitionCommitError, TransitionOutcome,
};
use crate::common::{self, read_generic_event_properties, write_generic_event_properties};

/// The event state, configuration and history of one object reporting
/// CHANGE_OF_STATE on a value it derives.
#[derive(Debug, Clone)]
pub(crate) struct ChangeOfStateReporting {
    /// The CHANGE_OF_STATE detector.
    event_detector: ChangeOfStateDetector,
    /// Event_Time_Stamps, Event_Message_Texts and the latest transition.
    event_history: EventHistory,
    /// Event_Detection_Enable: FALSE suspends the detector (Clause 13.2.2.1).
    event_detection_enable: bool,
    /// The values Alarm_Values may hold; any other element is
    /// VALUE_OUT_OF_RANGE.
    states: ListedStates,
}

impl ChangeOfStateReporting {
    /// Detection on, no alarm values, every transition acknowledged, and
    /// Notification_Class 0, as the other built-in detectors start.
    pub(crate) fn new(states: ListedStates) -> Self {
        Self {
            event_detector: ChangeOfStateDetector::default(),
            event_history: EventHistory::default(),
            event_detection_enable: true,
            states,
        }
    }

    /// Event_State as served.
    pub(crate) fn event_state(&self) -> EventState {
        self.event_detector.event_state
    }

    /// The standing Event_State and Acked_Transitions, as served, give.
    #[cfg(feature = "event-reporting")]
    pub(crate) fn event_standing(&self) -> crate::traits::EventStanding {
        crate::traits::EventStanding::of(
            self.event_detector.event_state,
            self.event_detector.acked_transitions,
        )
    }

    /// Alarm_Values as held, raw.
    pub(crate) fn alarm_values(&self) -> &[u32] {
        &self.event_detector.alarm_values
    }

    /// Replace Alarm_Values, checking each value as a network write would;
    /// a refused list leaves the one held. With `kept`, storage holds a
    /// list a write saved: the argument is checked and the saved list stays
    /// (#2331).
    pub(crate) fn set_alarm_values(&mut self, values: Vec<u32>, kept: bool) -> Result<(), Error> {
        let values = checked_raw_list(values, self.states)?;
        if !kept {
            self.event_detector.alarm_values = values;
        }
        Ok(())
    }

    /// Serve one of the event rows, or `None` for any other property.
    pub(crate) fn read(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Option<Result<PropertyValue, Error>> {
        if property == PropertyIdentifier::EVENT_DETECTION_ENABLE {
            return Some(Ok(PropertyValue::Boolean(self.event_detection_enable)));
        }
        if property == PropertyIdentifier::ALARM_VALUES {
            return Some(Ok(enumerated_list_value(&self.event_detector.alarm_values)));
        }
        if let Some(result) = read_generic_event_properties!(self.event_detector, property) {
            return Some(result);
        }
        self.event_history.read(property, array_index)
    }

    /// Take a network write of one of the writable event rows, or `None` for
    /// any other property. Acked_Transitions is refused with
    /// WRITE_ACCESS_DENIED; the rows nobody writes (Event_State,
    /// Event_Time_Stamps, Event_Message_Texts) are left to the object's
    /// metadata, which marks them read-only.
    pub(crate) fn write(
        &mut self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: &PropertyValue,
    ) -> Option<Result<(), Error>> {
        if property == PropertyIdentifier::ALARM_VALUES {
            return Some(
                enumerated_list(array_index, value, self.states).map(|values| {
                    self.event_detector.alarm_values = values;
                }),
            );
        }
        if property == PropertyIdentifier::EVENT_DETECTION_ENABLE {
            let PropertyValue::Boolean(enable) = *value else {
                return Some(Err(common::invalid_data_type_error()));
            };
            self.event_detection_enable = enable;
            if !enable {
                self.reset();
            }
            return Some(Ok(()));
        }
        if let Some(result) =
            self.event_history
                .write(property, array_index, value, self.event_detection_enable)
        {
            return Some(result);
        }
        write_generic_event_properties!(self.event_detector, property, value)
    }

    /// Back to the starting event state with detection turned off: NORMAL,
    /// every transition acknowledged, nothing pending and an empty history
    /// (Clause 12.32.34 asks for the initial values while it stays off).
    fn reset(&mut self) {
        self.event_detector.event_state = EventState::NORMAL;
        self.event_detector.acked_transitions = EventTransitionBits::all();
        self.event_detector.pending = None;
        self.event_detector.fault_reliability = None;
        self.event_history.reset();
    }

    /// The per-write evaluation, suspended while detection is off.
    pub(crate) fn propose(
        &mut self,
        watched: u32,
        reliability: Reliability,
        now: Instant,
    ) -> Option<TransitionOutcome> {
        if !self.event_detection_enable {
            return None;
        }
        let inhibited = self.event_history.options.inhibited();
        self.event_detector
            .propose(watched, reliability, inhibited, now)
    }

    /// The periodic tick, suspended while detection is off.
    pub(crate) fn tick(
        &mut self,
        watched: u32,
        reliability: Reliability,
        now: Instant,
    ) -> Option<TransitionOutcome> {
        if !self.event_detection_enable {
            return None;
        }
        let inhibited = self.event_history.options.inhibited();
        self.event_detector
            .tick_proposal(watched, reliability, inhibited, now)
    }

    /// When the pending transition is due, while detection is on.
    pub(crate) fn next_due(&self) -> Option<Instant> {
        if !self.event_detection_enable {
            return None;
        }
        self.event_detector.next_due()
    }

    /// Commit one transition through the shared kernel, then settle the
    /// detector's pending transition and fault edge. With detection off the
    /// kernel refuses every commit.
    pub(crate) fn commit(
        &mut self,
        commit: EventTransitionCommit,
        reliability: Reliability,
    ) -> Result<(), EventTransitionCommitError> {
        let change = commit.change.clone();
        EventTransitionState::new(
            self.event_detection_enable,
            &mut self.event_detector.event_state,
            &mut self.event_detector.acked_transitions,
            &mut self.event_history,
        )
        .commit(commit)?;
        self.event_detector.confirm_transition(&change, reliability);
        Ok(())
    }

    /// Acknowledge the latest transition to `event_state` stamped
    /// `timestamp`; with detection off there is nothing to acknowledge
    /// (NO_ALARM_CONFIGURED).
    pub(crate) fn acknowledge(
        &mut self,
        event_state: EventState,
        timestamp: &BACnetTimeStamp,
    ) -> Result<Option<EventStateChange>, Error> {
        if !self.event_detection_enable {
            return Err(crate::traits::no_alarm_configured());
        }
        self.event_history.acknowledge_correlated(
            &mut self.event_detector.acked_transitions,
            event_state,
            timestamp,
        )
    }

    /// What GetEnrollmentSummary reports for the object.
    pub(crate) fn enrollment_summary(&self) -> EnrollmentSummaryCapability {
        EnrollmentSummaryCapability {
            event_type: ChangeOfStateDetector::ALGORITHM,
            last_transition: self.event_history.last_transition(),
        }
    }

    /// Event_Message_Texts_Config and the Event_Algorithm_Inhibit pair.
    pub(crate) fn options(&mut self) -> &mut ReportingOptions {
        &mut self.event_history.options
    }

    /// The property Event_Algorithm_Inhibit follows, if any.
    pub(crate) fn inhibit_reference(
        &self,
    ) -> Option<bacnet_types::constructed::BACnetObjectPropertyReference> {
        self.event_history.options.inhibit_reference().cloned()
    }

    /// The rows an object keeping its reporting settings saves (#2331),
    /// with the object's `description` (#2364): the detector's two time
    /// delays and Alarm_Values among them.
    #[cfg(feature = "event-reporting")]
    pub(crate) fn reporting_rows(
        &self,
        description: &str,
    ) -> crate::write_config::reporting::ReportingRows {
        use crate::write_config::reporting::parameters::AlgorithmDetector;
        crate::write_config::reporting::ReportingRows {
            notification_class: self.event_detector.notification_class,
            event_enable: self.event_detector.event_enable,
            notify_type: self.event_detector.notify_type,
            event_detection_enable: self.event_detection_enable,
            options: self.event_history.options.clone(),
            description: description.into(),
            algorithm: self.event_detector.parameters(),
        }
    }

    /// Serve the saved rows of an object keeping its reporting settings,
    /// as it is built (#2331), a saved Description into the object's
    /// `description` (#2364). A saved time delay or Alarm_Values goes into
    /// the detector as a write of it does: the value is stored and nothing
    /// is evaluated.
    #[cfg(feature = "event-reporting")]
    pub(crate) fn restore_reporting_rows(
        &mut self,
        saved: &crate::write_config::ReportingWriteConfig,
        description: &mut String,
    ) {
        use crate::write_config::reporting::parameters::AlgorithmDetector;
        crate::write_config::reporting::RowFields {
            notification_class: &mut self.event_detector.notification_class,
            event_enable: &mut self.event_detector.event_enable,
            notify_type: &mut self.event_detector.notify_type,
            event_detection_enable: &mut self.event_detection_enable,
            options: &mut self.event_history.options,
            description,
        }
        .restore(saved);
        self.event_detector.restore_parameters(&saved.algorithm);
    }

    /// What `write`, of a time delay or of Alarm_Values, leaves of `rows`,
    /// or the refusal [`Self::write`] gives it: the list by the check that
    /// write runs, against this object's own states, and a delay on a
    /// detector of this kind (#2331).
    #[cfg(feature = "event-reporting")]
    pub(crate) fn parameter_after(
        &self,
        rows: &mut crate::write_config::AlgorithmWriteConfig,
        write: &crate::durable::PendingWrite,
    ) -> Result<(), Error> {
        if write.property == PropertyIdentifier::ALARM_VALUES {
            let values = enumerated_list(write.array_index, &write.value, self.states)?;
            rows.alarm_values = Some(values);
            return Ok(());
        }
        crate::write_config::reporting::parameters::after(&self.event_detector, rows, write)
    }
}

/// Implement `KeepsReporting` (`write_config::reporting`) and reporting
/// persistence for `$object`, which holds a
/// [`ChangeOfStateReporting`] in `reporting` and a `ReportingStore` in
/// `reporting_store` (#2331). The reporting rows have no setters to guard;
/// the object's list setters ask `kept_over_setter`, which this gives it.
///
/// The detector's two time delays and Alarm_Values are kept as algorithm
/// parameters. With `lists: field, settled_by: method`, the object holds
/// more lists of states in `field` (an Access Door's Fault_Values and
/// Masked_Alarm_Values), kept too, and `method` is what a write of any of
/// its lists runs afterwards; a restore runs it once, after every saved
/// list is in place.
macro_rules! keep_change_of_state_reporting {
    ($object:ty $(, lists: $lists:ident, settled_by: $settle:ident)?) => {
        $crate::write_config::reporting::impl_reporting_persistence!($object, without_tags);

        impl $object {
            /// Whether a setter of `property` leaves it alone: the object
            /// keeps its reporting settings and a write saved the row.
            fn kept_over_setter(&self, property: bacnet_types::enums::PropertyIdentifier) -> bool {
                #[cfg(feature = "event-reporting")]
                let kept = $crate::write_config::reporting::setter_gives_way(
                    &self.reporting_store,
                    self.oid,
                    property,
                );
                #[cfg(not(feature = "event-reporting"))]
                let kept = {
                    let _ = property;
                    false
                };
                kept
            }
        }

        #[cfg(feature = "event-reporting")]
        impl $crate::write_config::reporting::KeepsReporting for $object {
            fn reporting_store(&mut self) -> &mut $crate::write_config::reporting::ReportingStore {
                &mut self.reporting_store
            }

            fn reporting_store_ref(&self) -> &$crate::write_config::reporting::ReportingStore {
                &self.reporting_store
            }

            fn reporting_rows(&self) -> $crate::write_config::reporting::ReportingRows {
                #[allow(unused_mut)]
                let mut rows = self.reporting.reporting_rows(&self.description);
                $(self.$lists.lend_parameters(&mut rows.algorithm);)?
                rows
            }

            fn restore_reporting_rows(
                &mut self,
                saved: &$crate::write_config::ReportingWriteConfig,
            ) {
                self.reporting
                    .restore_reporting_rows(saved, &mut self.description);
                $(
                    self.$lists.restore_parameters(&saved.algorithm);
                    // What a write of a list does next, once for them all:
                    // a state the object held that the saved lists, taken
                    // together, don't admit goes back to NORMAL. With no
                    // list saved it changes nothing.
                    self.$settle();
                )?
            }

            fn parameter_after(
                &self,
                rows: &mut $crate::write_config::AlgorithmWriteConfig,
                write: &$crate::durable::PendingWrite,
            ) -> Result<(), bacnet_types::error::Error> {
                $(if let Some(result) = self.$lists.parameter_after(rows, write) {
                    return result;
                })?
                self.reporting.parameter_after(rows, write)
            }
        }
    };
}

pub(crate) use keep_change_of_state_reporting;

/// The states a list on a CHANGE_OF_STATE object may hold, such as its
/// Alarm_Values: members of the watched enumeration, named or proprietary,
/// other than its NORMAL state.
///
/// NORMAL is the state in which nothing is wrong. Listed as an alarm value it
/// would put a quiet object in alarm, and an object's other state lists (an
/// Access Door's Fault_Values and Masked_Alarm_Values) are no place for it
/// either, so every list built on these checks refuses it with
/// VALUE_OUT_OF_RANGE naming the element (#1149, #1401). Clause 13.3.2 has
/// the algorithm's alarm values stand for offnormal conditions, but no
/// object clause bars NORMAL from a list outright, so the refusal is the
/// stack's own reading.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ListedStates {
    /// The enumeration's NORMAL state, raw.
    pub(crate) normal: u32,
    /// Whether a raw value belongs to the enumeration, named or proprietary.
    pub(crate) in_range: fn(u32) -> bool,
}

impl ListedStates {
    /// Whether a list may hold `raw`.
    pub(crate) fn admits(self, raw: u32) -> bool {
        raw != self.normal && (self.in_range)(raw)
    }
}

/// The values a written list of states holds, such as Alarm_Values: a list of
/// Enumerated, where a value that isn't a list is its one element
/// (WriteProperty hands over a list, but a local write may pass one value
/// alone). An index is PROPERTY_IS_NOT_AN_ARRAY; more than
/// [`MAX_ALARM_VALUES`](crate::multistate::MAX_ALARM_VALUES) elements is
/// NO_SPACE_TO_WRITE_PROPERTY; an element of another datatype is
/// INVALID_DATA_TYPE and one `states` doesn't admit VALUE_OUT_OF_RANGE, each
/// naming the element.
pub(crate) fn enumerated_list(
    array_index: Option<u32>,
    value: &PropertyValue,
    states: ListedStates,
) -> Result<Vec<u32>, Error> {
    if array_index.is_some() {
        return Err(Error::protocol(
            ErrorClass::PROPERTY,
            ErrorCode::PROPERTY_IS_NOT_AN_ARRAY,
        ));
    }
    let items = match value {
        PropertyValue::List(items) => items.as_slice(),
        single => core::slice::from_ref(single),
    };
    let cap = crate::multistate::MAX_ALARM_VALUES;
    if items.len() > cap {
        let full = Error::protocol(ErrorClass::RESOURCES, ErrorCode::NO_SPACE_TO_WRITE_PROPERTY);
        return Err(common::at_list_element(full, cap));
    }
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            match *item {
                PropertyValue::Enumerated(raw) if states.admits(raw) => Ok(raw),
                PropertyValue::Enumerated(_) => Err(common::value_out_of_range_error()),
                _ => Err(common::invalid_data_type_error()),
            }
            .map_err(|error| common::at_list_element(error, index))
        })
        .collect()
}

/// [`enumerated_list`] for values an application sets: the same checks, as
/// a network write of the same list would meet them.
pub(crate) fn checked_raw_list(values: Vec<u32>, states: ListedStates) -> Result<Vec<u32>, Error> {
    let values = values.into_iter().map(PropertyValue::Enumerated).collect();
    enumerated_list(None, &PropertyValue::List(values), states)
}

/// [`enumerated_list`] read back: the raw values as a list of Enumerated.
pub(crate) fn enumerated_list_value(values: &[u32]) -> PropertyValue {
    PropertyValue::List(
        values
            .iter()
            .copied()
            .map(PropertyValue::Enumerated)
            .collect(),
    )
}

/// Implement the [`EventReporting`](crate::traits::EventReporting) of
/// `$object`, an object that holds a [`ChangeOfStateReporting`] in
/// `$reporting`, with `$watched` and `$reliability` paths to `&self` methods
/// returning the raw watched value and the Reliability served. The object
/// lends it with `crate::traits::lend_event_reporting!()`.
macro_rules! impl_change_of_state_reporting {
    ($object:ty, $reporting:ident, $watched:path, $reliability:path) => {
        impl $object {
            /// From the reporting's Event_State and Acked_Transitions.
            #[cfg(feature = "event-reporting")]
            fn built_in_event_standing(&self) -> $crate::traits::EventStanding {
                self.$reporting.event_standing()
            }
        }

        impl $crate::traits::EventReporting for $object {
            fn enrollment_summary_capability(
                &self,
            ) -> Option<$crate::event::EnrollmentSummaryCapability> {
                Some(self.$reporting.enrollment_summary())
            }

            fn evaluate_intrinsic_reporting(
                &mut self,
                now: bacnet_time::Instant,
            ) -> Option<$crate::event::TransitionOutcome> {
                let (watched, reliability) = ($watched(self), $reliability(self));
                self.$reporting.propose(watched, reliability, now)
            }

            fn tick_intrinsic_reporting(
                &mut self,
                now: bacnet_time::Instant,
            ) -> Option<$crate::event::TransitionOutcome> {
                let (watched, reliability) = ($watched(self), $reliability(self));
                self.$reporting.tick(watched, reliability, now)
            }

            fn next_due(&self) -> Option<bacnet_time::Instant> {
                self.$reporting.next_due()
            }

            fn commit_event_transition(
                &mut self,
                commit: $crate::event::EventTransitionCommit,
            ) -> Result<(), $crate::event::EventTransitionCommitError> {
                let reliability = $reliability(self);
                self.$reporting.commit(commit, reliability)
            }

            fn acknowledge_alarm(
                &mut self,
                event_state: bacnet_types::enums::EventState,
                timestamp: &bacnet_types::primitives::BACnetTimeStamp,
            ) -> Result<Option<$crate::event::EventStateChange>, bacnet_types::error::Error> {
                self.$reporting.acknowledge(event_state, timestamp)
            }

            fn event_algorithm_inhibit_reference(
                &self,
            ) -> Option<bacnet_types::constructed::BACnetObjectPropertyReference> {
                self.$reporting.inhibit_reference()
            }

            fn follow_event_algorithm_inhibit(&mut self, inhibit: bool) -> bool {
                self.$reporting.options().follow(inhibit)
            }
        }
    };
}

pub(crate) use impl_change_of_state_reporting;
