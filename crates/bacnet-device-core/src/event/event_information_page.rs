//! Bounded retained encoding, with strict projection validation of every
//! object the request reads.
use super::*;
use alloc::vec;
use bacnet_encoding::{primitives, tags};

/// Positive local limits; callback allocations, CPU and RSS are not bounded.
/// On an admitted request, every object read after the cursor that is in an
/// active event state has its strict projection validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GetEventInformationBudget {
    /// The objects a request may read: those the database's event index
    /// gives it ([`ObjectDatabase::event_walk`]), the ones before the cursor
    /// included, and every Notification Class, whose number it reads. Until
    /// #2920 this counted every object of the database.
    pub max_objects: usize,
    /// Maximum summaries retained in a response page.
    pub max_returned_summaries: usize,
    /// Complete encoded service ACK, excluding APDU/NPDU envelopes.
    pub max_service_ack_bytes: usize,
}

impl Default for GetEventInformationBudget {
    fn default() -> Self {
        Self {
            max_objects: 4096,
            max_returned_summaries: 256,
            max_service_ack_bytes: 16384,
        }
    }
}

impl GetEventInformationBudget {
    /// Reject zero configuration before startup or SC dialing.
    pub fn validate(&self) -> Result<(), Error> {
        // Whole static messages: the core formats nothing (#2187).
        for (message, value) in [
            (
                "event_information_max_objects must be positive",
                self.max_objects,
            ),
            (
                "event_information_max_returned_summaries must be positive",
                self.max_returned_summaries,
            ),
            (
                "event_information_max_service_ack_bytes must be positive",
                self.max_service_ack_bytes,
            ),
        ] {
            if value == 0 {
                return Err(Error::invalid_config(message));
            }
        }
        Ok(())
    }
}

/// Why a configured GetEventInformation built no page.
#[derive(Debug)]
pub enum EventInformationFailure {
    /// The request was refused: it didn't decode, or the page wouldn't
    /// encode. The host answers with this error.
    Service(Error),
    /// An object's summary didn't project: the request answers
    /// OPERATIONAL_PROBLEM, and the host can say which object and why.
    Projection(EventSummaryProblem),
    /// The request would read more objects than the budget admits.
    Objects,
    /// Not even one summary fits the byte budget.
    Bytes,
}

impl From<EventSummaryProblem> for EventInformationFailure {
    fn from(problem: EventSummaryProblem) -> Self {
        Self::Projection(problem)
    }
}

impl From<Error> for EventInformationFailure {
    fn from(error: Error) -> Self {
        Self::Service(error)
    }
}

/// Build a GetEventInformation ACK page within `budget`: the objects
/// read, the summaries retained and the octets of the service ACK.
pub fn handle_get_event_information_configured(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: GetEventInformationBudget,
) -> Result<(), EventInformationFailure> {
    configured(db, service_data, buf, budget, Walk::Index)
}

/// [`handle_get_event_information_configured`] reading every object of the
/// database instead of the ones its event index gives, and so with no
/// object limit: the reference a host's tests hold the index to. Behind
/// the `test-support` feature.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn handle_get_event_information_configured_reading_every_object(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: GetEventInformationBudget,
) -> Result<(), EventInformationFailure> {
    configured(db, service_data, buf, budget, Walk::Every)
}

fn configured(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: GetEventInformationBudget,
    walk: Walk,
) -> Result<(), EventInformationFailure> {
    let request =
        GetEventInformationRequest::decode(service_data).map_err(Error::into_request_reject)?;
    // Admission uses the same database view as the walk, before any
    // callbacks. The Notification Classes count too: the request reads each
    // one's number to find the classes its summaries name, and CreateObject
    // can add classes without limit.
    if matches!(walk, Walk::Index) {
        let class = bacnet_types::enums::ObjectType::NOTIFICATION_CLASS;
        let counted = db.event_walk(false).len() + db.count_by_type(class);
        // A class the walk gives (the object last borrowed, or one that
        // doesn't say where it stands) was counted twice. Only a request
        // that would be refused pays for telling.
        if counted > budget.max_objects
            && counted
                - db.event_walk(false)
                    .filter(|oid| oid.object_type() == class)
                    .count()
                > budget.max_objects
        {
            return Err(EventInformationFailure::Objects);
        }
    }
    let cursor = request
        .last_received_object_identifier
        .map(|oid| oid.encode());
    let mut classes = NotificationClasses::new(db);
    let mut page = Page::new(budget);
    for oid in walk.objects(db) {
        if cursor.is_some_and(|cursor| oid.encode() <= cursor) {
            continue;
        }
        let Some(object) = db.get(&oid) else {
            continue;
        };
        // Do not stop validating when the page is full.
        if let EventSummaryProjectionResult::Projected(summary) =
            project_event_summary(object, &mut classes)?
        {
            page.push(summary)?;
        }
    }
    page.finish(buf)
}

struct Page {
    budget: GetEventInformationBudget,
    encoded: BytesMut,
    prefix_len: usize,
    suffix_len: usize,
    count: usize,
    more: bool,
    closed: bool,
    #[cfg(test)]
    encodings: usize,
}

impl Page {
    fn new(budget: GetEventInformationBudget) -> Self {
        let mut encoded = BytesMut::new();
        tags::encode_opening_tag(&mut encoded, 0);
        let prefix_len = encoded.len();
        let suffix_len = Self::suffix(false).len();
        let closed = prefix_len + suffix_len > budget.max_service_ack_bytes;
        Self {
            budget,
            encoded,
            prefix_len,
            suffix_len,
            count: 0,
            more: false,
            closed,
            #[cfg(test)]
            encodings: 0,
        }
    }

    fn suffix(more: bool) -> BytesMut {
        let mut suffix = BytesMut::new();
        tags::encode_closing_tag(&mut suffix, 0);
        primitives::encode_ctx_boolean(&mut suffix, 1, more);
        suffix
    }

    fn push(&mut self, summary: EventSummary) -> Result<(), Error> {
        if self.closed || self.count == self.budget.max_returned_summaries {
            self.more = true;
            self.closed = true;
            return Ok(());
        }
        // Reuse the authoritative codec for one candidate, never a full-page
        // clone or prefix re-encoding. Only its small ACK wrappers are discarded.
        let mut candidate = BytesMut::new();
        #[cfg(test)]
        {
            self.encodings += 1;
        }
        GetEventInformationAck {
            list_of_event_summaries: vec![summary],
            more_events: false,
        }
        .encode(&mut candidate)?;
        let item = &candidate[self.prefix_len..candidate.len() - self.suffix_len];
        let remaining = self
            .budget
            .max_service_ack_bytes
            .saturating_sub(self.encoded.len() + self.suffix_len);
        if item.len() > remaining {
            self.more = true;
            self.closed = true;
        } else {
            self.encoded.extend_from_slice(item);
            self.count += 1;
            self.closed = self.encoded.len() + self.suffix_len == self.budget.max_service_ack_bytes;
        }
        Ok(())
    }

    fn finish(mut self, buf: &mut BytesMut) -> Result<(), EventInformationFailure> {
        if self.encoded.len() + self.suffix_len > self.budget.max_service_ack_bytes
            || (self.count == 0 && self.more)
        {
            return Err(EventInformationFailure::Bytes);
        }
        self.encoded.extend_from_slice(&Self::suffix(self.more));
        buf.extend_from_slice(&self.encoded);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bacnet_types::enums::ObjectType;

    fn summary(timestamp: BACnetTimeStamp, state: u32) -> EventSummary {
        EventSummary {
            object_identifier: ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap(),
            event_state: EventState::from_raw(state),
            acknowledged_transitions: EventTransitionBits::all(),
            event_timestamps: std::array::from_fn(|_| timestamp.clone()),
            notify_type: NotifyType::from_raw(state),
            event_enable: EventTransitionBits::all(),
            event_priorities: [0, 100, 255],
        }
    }

    /// The refusal reads as it did when the server formatted it.
    #[test]
    fn zero_limits_are_refused_with_the_formatted_text() {
        let default = GetEventInformationBudget::default();
        for (name, budget) in [
            (
                "event_information_max_objects",
                GetEventInformationBudget {
                    max_objects: 0,
                    ..default
                },
            ),
            (
                "event_information_max_returned_summaries",
                GetEventInformationBudget {
                    max_returned_summaries: 0,
                    ..default
                },
            ),
            (
                "event_information_max_service_ack_bytes",
                GetEventInformationBudget {
                    max_service_ack_bytes: 0,
                    ..default
                },
            ),
        ] {
            let Err(Error::InvalidConfig(message)) = budget.validate() else {
                panic!("a zero {name} must be refused as configuration");
            };
            assert_eq!(message.to_string(), format!("{name} must be positive"));
        }
        default.validate().unwrap();
    }

    #[test]
    fn get_event_information_incremental_codec_matches_wrappers_and_widths() {
        use bacnet_types::primitives::{Date, Time};
        let time = Time {
            hour: 1,
            minute: 2,
            second: 3,
            hundredths: 4,
        };
        for timestamp in [
            BACnetTimeStamp::SequenceNumber(0),
            BACnetTimeStamp::SequenceNumber(65535),
            BACnetTimeStamp::Time(time),
            BACnetTimeStamp::DateTime {
                date: Date {
                    year: 126,
                    month: 9,
                    day: 8,
                    day_of_week: 2,
                },
                time,
            },
        ] {
            for state in [0, 255, 256, 65536, u32::MAX] {
                for more in [false, true] {
                    let item = summary(timestamp.clone(), state);
                    let mut expected = BytesMut::new();
                    GetEventInformationAck {
                        list_of_event_summaries: vec![item.clone()],
                        more_events: more,
                    }
                    .encode(&mut expected)
                    .unwrap();
                    let mut page = Page::new(GetEventInformationBudget {
                        max_service_ack_bytes: expected.len(),
                        ..Default::default()
                    });
                    page.push(item.clone()).unwrap();
                    if more {
                        page.push(item.clone()).unwrap();
                    }
                    assert_eq!(page.encodings, 1);
                    let mut actual = BytesMut::new();
                    page.finish(&mut actual).unwrap();
                    assert_eq!(actual, expected);
                    let mut under = Page::new(GetEventInformationBudget {
                        max_service_ack_bytes: expected.len() - 1,
                        ..Default::default()
                    });
                    under.push(item.clone()).unwrap();
                    for _ in 0..100 {
                        under.push(item.clone()).unwrap();
                    }
                    assert_eq!(under.encodings, 1);
                    assert!(matches!(
                        under.finish(&mut BytesMut::new()),
                        Err(EventInformationFailure::Bytes)
                    ));
                }
            }
        }
    }

    #[test]
    fn get_event_information_overflow_closes_prefix_no_smaller_rescue() {
        let small = summary(BACnetTimeStamp::SequenceNumber(0), 0);
        let large = summary(BACnetTimeStamp::SequenceNumber(65535), u32::MAX);
        let mut one = BytesMut::new();
        GetEventInformationAck {
            list_of_event_summaries: vec![small.clone()],
            more_events: false,
        }
        .encode(&mut one)
        .unwrap();
        let mut page = Page::new(GetEventInformationBudget {
            max_service_ack_bytes: 2 * one.len() - 4,
            ..Default::default()
        });
        page.push(small.clone()).unwrap();
        page.push(large).unwrap();
        page.push(small).unwrap();
        assert_eq!((page.count, page.encodings, page.more), (1, 2, true));
        let mut out = BytesMut::new();
        page.finish(&mut out).unwrap();
        assert_eq!(out.len(), one.len());
        assert!(GetEventInformationAck::decode(&out).unwrap().more_events);
    }
}
