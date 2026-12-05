//! The drives of the reporters a fault or a plain write doesn't move.

use bacnet_device_core::event::{after_write, sweep};
use bacnet_objects::catalogue::representatives;

use super::super::*;
use super::Run;

impl Run {
    /// An object of `object_type`: the first the database holds, or the
    /// catalogue's, put back after a removal.
    fn one_of(&mut self, object_type: ObjectType) -> ObjectIdentifier {
        if let Some(oid) = self.db.find_by_type(object_type).into_iter().min() {
            return oid;
        }
        let object = representatives()
            .into_iter()
            .find(|object| object.object_identifier().object_type() == object_type)
            .expect("the catalogue has one of every type");
        let oid = object.object_identifier();
        self.db.add(object).unwrap();
        oid
    }

    /// The reporters a fault or a plain write doesn't move: a Binary or
    /// Multi-state Output by a feedback value that leaves its command, an Access Door by its alarm
    /// state, the three logs by a record past their threshold (BUFFER_READY),
    /// and the Event Enrollments by an evaluation pass.
    pub(super) fn drive_a_reporter(&mut self) {
        use PropertyIdentifier as P;
        let now = self.instant();
        let on = self.rng.below(3) != 0;
        let (oid, writes): (_, Vec<(P, PropertyValue, Option<u8>)>) = match self.rng.below(10) {
            0 => (
                self.one_of(ObjectType::BINARY_OUTPUT),
                vec![
                    (
                        P::EVENT_DETECTION_ENABLE,
                        PropertyValue::Boolean(true),
                        None,
                    ),
                    (
                        P::FEEDBACK_VALUE,
                        PropertyValue::Enumerated(u32::from(on)),
                        None,
                    ),
                ],
            ),
            1 => (
                self.one_of(ObjectType::ACCESS_DOOR),
                vec![
                    (
                        P::ALARM_VALUES,
                        PropertyValue::List(vec![PropertyValue::Enumerated(1)]),
                        None,
                    ),
                    (P::OUT_OF_SERVICE, PropertyValue::Boolean(true), None),
                    (
                        P::DOOR_ALARM_STATE,
                        PropertyValue::Enumerated(u32::from(on)),
                        None,
                    ),
                ],
            ),
            2 => {
                crate::event_enrollment::evaluate_event_enrollments_for_delivery(&mut self.db, 1);
                return;
            }
            3 => (
                self.one_of(ObjectType::MULTI_STATE_OUTPUT),
                vec![
                    (
                        P::EVENT_DETECTION_ENABLE,
                        PropertyValue::Boolean(true),
                        None,
                    ),
                    (
                        P::FEEDBACK_VALUE,
                        PropertyValue::Unsigned(1 + u64::from(on)),
                        None,
                    ),
                ],
            ),
            7..=9 => {
                // A fault, or its end, on a reporter of a type picked from
                // the catalogue, so no type depends on the run's luck.
                let types: Vec<ObjectType> = representatives()
                    .iter()
                    .filter(|object| object.event_reporting().is_some())
                    .map(|object| object.object_identifier().object_type())
                    .collect();
                let object_type = self.rng.pick(&types);
                let oid = self.one_of(object_type);
                let reliability = if on {
                    bacnet_types::enums::Reliability::COMMUNICATION_FAILURE
                } else {
                    bacnet_types::enums::Reliability::NO_FAULT_DETECTED
                };
                if let Some(eval) = self
                    .db
                    .get_mut(&oid)
                    .and_then(|object| object.reliability_eval())
                {
                    let _ = eval.set_reliability(reliability);
                }
                (oid, Vec::new())
            }
            log => {
                let object_type = [
                    ObjectType::TREND_LOG,
                    ObjectType::EVENT_LOG,
                    ObjectType::TREND_LOG_MULTIPLE,
                ][log - 4];
                let oid = self.one_of(object_type);
                let value = self.now % 24;
                if let Some(object) = self.db.get_mut(&oid) {
                    let _ = object.write_property(
                        P::NOTIFICATION_THRESHOLD,
                        None,
                        PropertyValue::Unsigned(1),
                        None,
                    );
                    let _ =
                        object.write_property(P::ENABLE, None, PropertyValue::Boolean(true), None);
                    if let Some(log) = object.log_buffer_mut() {
                        let _ = match object_type {
                            ObjectType::TREND_LOG => {
                                log.add_trend_record(super::read_range::record(value))
                            }
                            ObjectType::EVENT_LOG => {
                                log.add_event_log_record(super::read_range::event_record(value))
                            }
                            _ => log.add_trend_multiple_record(super::read_range::multiple_record(
                                value,
                            )),
                        };
                    }
                }
                (oid, Vec::new())
            }
        };
        if let Some(object) = self.db.get_mut(&oid) {
            for (property, value, priority) in writes {
                let _ = object.write_property(property, None, value, priority);
            }
        }
        let _ = after_write(&mut self.db, &oid, now);
        sweep(&mut self.db, now, |_, _| {});
    }
}
