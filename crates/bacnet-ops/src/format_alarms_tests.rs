//! The GetEventInformation pager of `format::alarms`, run under Tokio
//! with this crate's error: a broken paging rule is [`OpsError::Paging`].
//! The formatter's other tests are `bacnet-ops-core`'s, which has no
//! runtime.

use std::cell::RefCell;

use bacnet_services::alarm_event::{EventSummary, GetEventInformationAck};
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::enums::{EventState, NotifyType, ObjectType};
use bacnet_types::primitives::{BACnetTimeStamp, Date, ObjectIdentifier, Time};

use crate::error::{OpsError, PagingFault};
use crate::format::alarms::{read_event_information, read_event_information_until};

fn ai(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).unwrap()
}

fn summary(object: ObjectIdentifier) -> EventSummary {
    EventSummary {
        object_identifier: object,
        event_state: EventState::HIGH_LIMIT,
        acknowledged_transitions: EventTransitionBits::TO_FAULT | EventTransitionBits::TO_NORMAL,
        event_timestamps: [
            BACnetTimeStamp::DateTime {
                date: Date {
                    year: 126,
                    month: 10,
                    day: 25,
                    day_of_week: 7,
                },
                time: Time {
                    hour: 14,
                    minute: 30,
                    second: 5,
                    hundredths: 0,
                },
            },
            BACnetTimeStamp::SequenceNumber(42),
            BACnetTimeStamp::Time(Time {
                hour: 7,
                minute: 0,
                second: 0,
                hundredths: 0,
            }),
        ],
        notify_type: NotifyType::ALARM,
        event_enable: EventTransitionBits::all(),
        event_priorities: [3, 5, 200],
    }
}

/// A device answering from `pages`, each page the objects after the
/// cursor it was asked for; records the cursors asked for.
struct Pages {
    pages: Vec<(Vec<u32>, bool)>,
    asked: RefCell<Vec<Option<u32>>>,
}

impl Pages {
    fn new(pages: Vec<(Vec<u32>, bool)>) -> Self {
        Self {
            pages,
            asked: RefCell::new(Vec::new()),
        }
    }

    fn answer(
        &self,
        after: Option<ObjectIdentifier>,
    ) -> std::future::Ready<Result<GetEventInformationAck, OpsError>> {
        let mut asked = self.asked.borrow_mut();
        let (objects, more) = self.pages[asked.len()].clone();
        asked.push(after.map(|object| object.instance_number()));
        std::future::ready(Ok(GetEventInformationAck {
            list_of_event_summaries: objects.into_iter().map(|n| summary(ai(n))).collect(),
            more_events: more,
        }))
    }
}

fn instances(summaries: &[EventSummary]) -> Vec<u32> {
    summaries
        .iter()
        .map(|summary| summary.object_identifier.instance_number())
        .collect()
}

#[tokio::test]
async fn paging_follows_more_events_from_the_last_object() {
    let device = Pages::new(vec![
        (vec![1, 2], true),
        (vec![3, 4], true),
        (vec![5], false),
    ]);
    let (summaries, more) = read_event_information(100, |after| device.answer(after))
        .await
        .unwrap();
    assert_eq!(instances(&summaries), [1, 2, 3, 4, 5]);
    assert!(!more);
    assert_eq!(*device.asked.borrow(), [None, Some(2), Some(4)]);
}

/// A stop asked before each later answer ends the reading with what was
/// read and "more"; the first answer is always fetched.
#[tokio::test]
async fn paging_stops_when_asked_and_says_more_remain() {
    let device = Pages::new(vec![
        (vec![1, 2], true),
        (vec![3, 4], true),
        (vec![5], false),
    ]);
    let asked = std::cell::Cell::new(0);
    let stop = || {
        asked.set(asked.get() + 1);
        asked.get() > 1
    };
    let (summaries, more) = read_event_information_until(100, stop, |after| device.answer(after))
        .await
        .unwrap();
    assert_eq!(instances(&summaries), [1, 2, 3, 4]);
    assert!(more);
    assert_eq!(*device.asked.borrow(), [None, Some(2)]);
    let device = Pages::new(vec![(vec![1], true)]);
    let (summaries, more) =
        read_event_information_until(100, || true, |after| device.answer(after))
            .await
            .unwrap();
    assert_eq!(instances(&summaries), [1]);
    assert!(more);
}

#[tokio::test]
async fn paging_stops_at_the_cap_and_says_more_remain() {
    let device = Pages::new(vec![(vec![1, 2], true), (vec![3, 4], true)]);
    let (summaries, more) = read_event_information(3, |after| device.answer(after))
        .await
        .unwrap();
    assert_eq!(instances(&summaries), [1, 2, 3]);
    assert!(more);
    assert_eq!(device.asked.borrow().len(), 2);

    // A cap met exactly by a last page is not "more".
    let device = Pages::new(vec![(vec![1, 2], true), (vec![3], false)]);
    let (summaries, more) = read_event_information(3, |after| device.answer(after))
        .await
        .unwrap();
    assert_eq!(instances(&summaries), [1, 2, 3]);
    assert!(!more);
}

#[tokio::test]
async fn a_device_that_never_advances_is_an_error() {
    for pages in [vec![(vec![], true)], vec![(vec![1], true), (vec![], true)]] {
        let device = Pages::new(pages.clone());
        let error = read_event_information(100, |after| device.answer(after))
            .await
            .unwrap_err();
        assert!(
            matches!(error, OpsError::Paging(PagingFault::Stalled { .. })),
            "{pages:?}: {error:?}"
        );
        assert_eq!(
            error.to_string(),
            "GetEventInformation said more remain but named no new object"
        );
    }
}

#[tokio::test]
async fn a_device_that_repeats_an_object_is_an_error() {
    for (pages, repeated) in [
        // The last object again.
        (vec![(vec![1], true), (vec![1], true)], 1),
        // A loop back to the start: A,B then C,D then A,B.
        (
            vec![(vec![1, 2], true), (vec![3, 4], true), (vec![1, 2], true)],
            1,
        ),
        // A repeat inside one answer.
        (vec![(vec![5, 5], false)], 5),
    ] {
        let device = Pages::new(pages.clone());
        let error = read_event_information(100, |after| device.answer(after))
            .await
            .unwrap_err();
        // A paging rule broken, once an encoding error's text (#2560).
        assert!(
            matches!(
                &error,
                OpsError::Paging(PagingFault::Repeated { object, .. }) if *object == ai(repeated)
            ),
            "{error:?}"
        );
        assert_eq!(
            error.to_string(),
            format!("GetEventInformation named analog-input:{repeated} again"),
            "{pages:?}: {error}"
        );
    }
}
