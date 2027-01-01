//! Write_Every_Scheduled_Action (Addendum 135-2020bv, #2853): the property
//! follows the claimed revision, and with it TRUE every scheduled action
//! writes the references, across a repeated value, Schedule_Default coming
//! back at midnight or after a NULL, and a change of the clock.

use super::*;
use crate::database::ObjectDatabase;
use crate::traits::ClaimToken;
use bacnet_types::constructed::{BACnetCalendarEntry, BACnetWeekNDay, SpecialEventPeriod};
use bacnet_types::error::RemoteError;
use bacnet_types::protocol_revision::RevisionError;

const P: PropertyIdentifier = PropertyIdentifier::WRITE_EVERY_SCHEDULED_ACTION;
const R22: ProtocolRevision = ProtocolRevision::R22;
const R23: ProtocolRevision = ProtocolRevision::R23;
const R24: ProtocolRevision = ProtocolRevision::R24;

/// Monday 14 September 2026, and the Tuesday after.
fn monday() -> SpecificDate {
    SpecificDate::new(2026, 9, 14).unwrap()
}

fn tuesday() -> SpecificDate {
    SpecificDate::new(2026, 9, 15).unwrap()
}

fn at(hour: u8, minute: u8) -> Time {
    Time {
        hour,
        minute,
        second: 0,
        hundredths: 0,
    }
}

fn real(value: f32) -> PropertyValue {
    PropertyValue::Real(value)
}

fn tv(time: Time, value: PropertyValue) -> BACnetTimeValue {
    BACnetTimeValue { time, value }
}

fn code(result: Result<impl core::fmt::Debug, Error>) -> ErrorCode {
    match result {
        Err(Error::Remote(RemoteError::Error { code, .. })) => code,
        other => panic!("expected an error, got {other:?}"),
    }
}

/// The claim refusal in `result`.
fn refusal(result: Result<impl core::fmt::Debug, impl Into<Error>>) -> RevisionError {
    match result.map_err(Into::into) {
        Err(Error::Revision(error)) => error,
        other => panic!("expected a claim refusal, got {other:?}"),
    }
}

fn listed(schedule: &ScheduleObject) -> bool {
    schedule
        .property_metadata()
        .iter()
        .any(|row| row.property_identifier == P)
}

/// The refusal a claim below 24 gives a Schedule set TRUE.
fn needs_24(claimed: ProtocolRevision) -> RevisionError {
    RevisionError::Property {
        object_type: ObjectType::SCHEDULE,
        property: P,
        claimed,
        needs: Some(R24),
    }
}

/// A Schedule commanding AV-1, default 18.0. Monday: 21.0 from 08:00, 21.0
/// again from 12:00, 18.0 from 17:00. Tuesday has no entries. Told `claimed`
/// and set to `every`.
fn occupancy(claimed: ProtocolRevision, every: bool) -> ScheduleObject {
    let mut schedule = ScheduleObject::new(1, "SCH-1", real(18.0)).unwrap();
    schedule
        .set_weekly_schedule(
            0,
            vec![
                tv(at(8, 0), real(21.0)),
                tv(at(12, 0), real(21.0)),
                tv(at(17, 0), real(18.0)),
            ],
        )
        .unwrap();
    schedule
        .add_object_property_reference(BACnetObjectPropertyReference::new(
            ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap(),
            PropertyIdentifier::PRESENT_VALUE.to_raw(),
        ))
        .unwrap();
    schedule.tell_claim(claimed, &ClaimToken::new()).unwrap();
    schedule.set_write_every_scheduled_action(every);
    schedule
}

/// What one pass writes, by value: `None` for no write.
fn pass(schedule: &mut ScheduleObject, today: SpecificDate, time: Time) -> Option<PropertyValue> {
    schedule
        .tick_schedule(today, time, &|_| false)
        .map(|write| write.value)
}

#[test]
fn absent_below_24_present_from_it_false_and_writable() {
    let mut schedule = ScheduleObject::new(1, "SCH-1", PropertyValue::Null).unwrap();
    for claimed in [R22, R23] {
        schedule.tell_claim(claimed, &ClaimToken::new()).unwrap();
        assert!(!listed(&schedule), "{claimed}");
        assert_eq!(
            code(schedule.read_property(P, None)),
            ErrorCode::UNKNOWN_PROPERTY
        );
        assert_eq!(
            code(schedule.write_property(P, None, PropertyValue::Boolean(true), None)),
            ErrorCode::UNKNOWN_PROPERTY
        );
        assert!(!schedule.write_every_scheduled_action());
    }
    schedule.tell_claim(R24, &ClaimToken::new()).unwrap();
    assert!(listed(&schedule));
    // Last in Property_List, after the 135-2020 rows.
    let PropertyValue::List(list) = schedule
        .read_property(PropertyIdentifier::PROPERTY_LIST, None)
        .unwrap()
    else {
        panic!("Property_List is a list");
    };
    assert_eq!(list.last(), Some(&PropertyValue::Enumerated(P.to_raw())));
    assert_eq!(
        schedule.read_property(P, None).unwrap(),
        PropertyValue::Boolean(false)
    );
    schedule
        .write_property(P, None, PropertyValue::Boolean(true), None)
        .unwrap();
    assert!(schedule.write_every_scheduled_action());
    assert_eq!(
        schedule.read_property(P, None).unwrap(),
        PropertyValue::Boolean(true)
    );
    assert_eq!(
        code(schedule.write_property(P, None, PropertyValue::Unsigned(1), None)),
        ErrorCode::INVALID_DATA_TYPE
    );
    assert_eq!(
        code(schedule.write_property(P, Some(1), PropertyValue::Boolean(false), None)),
        ErrorCode::PROPERTY_IS_NOT_AN_ARRAY
    );
    // Writable out of service too, as the rest of the configuration is.
    schedule
        .write_property(
            PropertyIdentifier::OUT_OF_SERVICE,
            None,
            PropertyValue::Boolean(true),
            None,
        )
        .unwrap();
    schedule
        .write_property(P, None, PropertyValue::Boolean(false), None)
        .unwrap();
    assert!(!schedule.write_every_scheduled_action());
}

/// TRUE is revision 24's: the row is there whatever the claim told, and no
/// claim below 24 takes the Schedule until it is FALSE again.
#[test]
fn true_holds_the_schedule_at_24() {
    let mut schedule = ScheduleObject::new(1, "SCH-1", PropertyValue::Null).unwrap();
    schedule.set_write_every_scheduled_action(true);
    assert!(listed(&schedule));
    assert_eq!(
        schedule.read_property(P, None).unwrap(),
        PropertyValue::Boolean(true)
    );
    for claimed in [R22, R23] {
        // Asked first, it refuses what being told refuses.
        assert_eq!(refusal(schedule.check_claim(claimed)), needs_24(claimed));
        assert_eq!(
            refusal(schedule.tell_claim(claimed, &ClaimToken::new())),
            needs_24(claimed)
        );
    }
    schedule.check_claim(R24).unwrap();
    schedule.tell_claim(R24, &ClaimToken::new()).unwrap();
    assert_eq!(
        refusal(schedule.tell_claim(R22, &ClaimToken::new())),
        needs_24(R22)
    );
    assert_eq!(schedule.protocol_revision(), R24);
    schedule.set_write_every_scheduled_action(false);
    schedule.tell_claim(R22, &ClaimToken::new()).unwrap();
    assert!(!listed(&schedule));
}

/// The database tells a Schedule its claim as it comes in, and a new claim
/// before it judges the Schedule by it: told 22 while FALSE it drops the
/// row and fits, TRUE holds it at 24. Outside a database it is judged as
/// it stands, at the claim it was told last.
#[test]
fn the_database_keeps_the_row_in_step_with_its_claim() {
    let oid = ObjectIdentifier::new(ObjectType::SCHEDULE, 1).unwrap();
    let new = || Box::new(ScheduleObject::new(1, "SCH-1", PropertyValue::Null).unwrap());
    let read = |db: &ObjectDatabase| db.get(&oid).unwrap().read_property(P, None);

    let mut at_22 = ObjectDatabase::with_protocol_revision(R22);
    at_22.add(new()).unwrap();
    assert_eq!(code(read(&at_22)), ErrorCode::UNKNOWN_PROPERTY);
    let mut set = new();
    set.set_write_every_scheduled_action(true);
    assert_eq!(refusal(at_22.add(set)), needs_24(R22));

    let mut db = ObjectDatabase::with_protocol_revision(R24);
    db.add(new()).unwrap();
    assert_eq!(read(&db).unwrap(), PropertyValue::Boolean(false));
    db.set_protocol_revision(R22).unwrap();
    assert_eq!(code(read(&db)), ErrorCode::UNKNOWN_PROPERTY);
    db.set_protocol_revision(R24).unwrap();
    db.get_mut(&oid)
        .unwrap()
        .write_property(P, None, PropertyValue::Boolean(true), None)
        .unwrap();
    assert_eq!(refusal(db.set_protocol_revision(R23)), needs_24(R23));
    assert_eq!(db.protocol_revision(), R24);
    assert_eq!(read(&db).unwrap(), PropertyValue::Boolean(true));
    // The adapter's pre-check, and an add, judge it as it stands.
    let mut told = ScheduleObject::new(1, "SCH-1", PropertyValue::Null).unwrap();
    told.tell_claim(R24, &ClaimToken::new()).unwrap();
    assert_eq!(
        refusal(crate::database::check_claim(R22, &told)),
        needs_24(R22)
    );
    told.tell_claim(R22, &ClaimToken::new()).unwrap();
    crate::database::check_claim(R22, &told).unwrap();
    told.set_write_every_scheduled_action(true);
    assert_eq!(
        refusal(crate::database::check_claim(R22, &told)),
        needs_24(R22)
    );
}

/// A time-value that repeats the value, Schedule_Default after a NULL and
/// again at midnight: written each time under TRUE, never under FALSE. A
/// pass inside one action writes nothing either way.
#[test]
fn every_action_is_written_under_true_only() {
    for every in [false, true] {
        let mut schedule = occupancy(R24, every);
        schedule
            .set_weekly_schedule(
                1,
                vec![tv(at(6, 0), real(18.0)), tv(at(9, 0), PropertyValue::Null)],
            )
            .unwrap();
        let repeat = every.then_some(real(21.0));
        let default = every.then_some(real(18.0));
        // Entering the period writes, as before.
        assert_eq!(pass(&mut schedule, monday(), at(7, 0)), Some(real(18.0)));
        assert_eq!(pass(&mut schedule, monday(), at(7, 59)), None);
        assert_eq!(pass(&mut schedule, monday(), at(8, 0)), Some(real(21.0)));
        assert_eq!(pass(&mut schedule, monday(), at(11, 0)), None);
        // 12:00 repeats 21.0.
        assert_eq!(pass(&mut schedule, monday(), at(12, 0)), repeat, "{every}");
        assert_eq!(pass(&mut schedule, monday(), at(12, 1)), None);
        assert_eq!(pass(&mut schedule, monday(), at(17, 0)), Some(real(18.0)));
        // Tuesday: Schedule_Default from midnight, 18.0 as before; then
        // 18.0 from 06:00; then the NULL at 09:00 hands back to the
        // default, 18.0 again.
        assert_eq!(pass(&mut schedule, tuesday(), at(0, 0)), default, "{every}");
        assert_eq!(pass(&mut schedule, tuesday(), at(0, 1)), None);
        assert_eq!(pass(&mut schedule, tuesday(), at(6, 0)), default, "{every}");
        assert_eq!(pass(&mut schedule, tuesday(), at(9, 0)), default, "{every}");
        assert_eq!(pass(&mut schedule, tuesday(), at(23, 59)), None);
    }
}

/// Each day starts at midnight, so the same source on the next day is a new
/// action: Schedule_Default all Monday and all Tuesday is written again at
/// Tuesday's midnight under TRUE.
#[test]
fn schedule_default_is_a_new_action_each_midnight() {
    for every in [false, true] {
        let mut schedule = ScheduleObject::new(1, "SCH-1", real(18.0)).unwrap();
        schedule
            .add_object_property_reference(BACnetObjectPropertyReference::new(
                ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap(),
                PropertyIdentifier::PRESENT_VALUE.to_raw(),
            ))
            .unwrap();
        schedule.tell_claim(R24, &ClaimToken::new()).unwrap();
        schedule.set_write_every_scheduled_action(every);
        assert_eq!(pass(&mut schedule, monday(), at(0, 0)), Some(real(18.0)));
        assert_eq!(pass(&mut schedule, monday(), at(23, 59)), None);
        assert_eq!(
            pass(&mut schedule, tuesday(), at(0, 0)),
            every.then_some(real(18.0)),
            "{every}"
        );
        assert_eq!(pass(&mut schedule, tuesday(), at(0, 1)), None);
    }
}

/// The clock set back from the 12:00 entry into the 08:00 one brings that
/// entry into effect again, and moved within one entry it brings nothing.
#[test]
fn a_clock_change_that_brings_an_entry_in_is_written_under_true_only() {
    for every in [false, true] {
        let mut schedule = occupancy(R24, every);
        assert_eq!(pass(&mut schedule, monday(), at(12, 30)), Some(real(21.0)));
        // Set back to 10:00: the 08:00 entry, 21.0, comes into effect.
        assert_eq!(
            pass(&mut schedule, monday(), at(10, 0)),
            every.then_some(real(21.0)),
            "{every}"
        );
        // Forward to 11:30: still the 08:00 entry.
        assert_eq!(pass(&mut schedule, monday(), at(11, 30)), None);
        // Forward past 12:00 to 16:00: the 12:00 entry again.
        assert_eq!(
            pass(&mut schedule, monday(), at(16, 0)),
            every.then_some(real(21.0)),
            "{every}"
        );
    }
}

/// A special event taking over from the weekly entry with the same value
/// is a new action, and turning the property on writes nothing until the
/// next one.
#[test]
fn an_exception_taking_over_is_an_action_and_turning_on_is_not() {
    let mut schedule = occupancy(R24, false);
    schedule
        .add_exception(BACnetSpecialEvent {
            period: SpecialEventPeriod::CalendarEntry(BACnetCalendarEntry::WeekNDay(
                BACnetWeekNDay {
                    month: 0xFF,
                    week_of_month: 0xFF,
                    day_of_week: 1,
                },
            )),
            list_of_time_values: vec![tv(at(9, 0), real(21.0))],
            event_priority: 5,
        })
        .unwrap();
    assert_eq!(pass(&mut schedule, monday(), at(8, 30)), Some(real(21.0)));
    schedule.set_write_every_scheduled_action(true);
    assert_eq!(pass(&mut schedule, monday(), at(8, 31)), None);
    assert_eq!(pass(&mut schedule, monday(), at(9, 0)), Some(real(21.0)));
    // The exception's 09:00 entry outranks the weekly 12:00 one all day.
    assert_eq!(pass(&mut schedule, monday(), at(12, 0)), None);
}

/// Out of service, the calculation stops; back in service, an entry that
/// came into effect meanwhile is a new action under TRUE.
#[test]
fn an_entry_that_came_in_out_of_service_is_written_on_the_return() {
    let mut schedule = occupancy(R24, true);
    assert_eq!(pass(&mut schedule, monday(), at(8, 30)), Some(real(21.0)));
    let out_of_service = |schedule: &mut ScheduleObject, on| {
        schedule
            .write_property(
                PropertyIdentifier::OUT_OF_SERVICE,
                None,
                PropertyValue::Boolean(on),
                None,
            )
            .unwrap();
    };
    out_of_service(&mut schedule, true);
    assert_eq!(pass(&mut schedule, monday(), at(12, 30)), None);
    out_of_service(&mut schedule, false);
    assert_eq!(pass(&mut schedule, monday(), at(12, 31)), Some(real(21.0)));
    assert_eq!(pass(&mut schedule, monday(), at(12, 32)), None);
}

/// A special event of `period` and `priority` with one time-value.
fn event(period: BACnetCalendarEntry, priority: u64, entry: BACnetTimeValue) -> BACnetSpecialEvent {
    BACnetSpecialEvent {
        period: SpecialEventPeriod::CalendarEntry(period),
        list_of_time_values: vec![entry],
        event_priority: priority,
    }
}

/// Every Monday.
fn mondays() -> BACnetCalendarEntry {
    BACnetCalendarEntry::WeekNDay(BACnetWeekNDay {
        month: 0xFF,
        week_of_month: 0xFF,
        day_of_week: 1,
    })
}

/// One date: `day` of September 2026.
fn september(day: u8, day_of_week: u8) -> BACnetCalendarEntry {
    BACnetCalendarEntry::Date(Date {
        year: 126,
        month: 9,
        day,
        day_of_week,
    })
}

/// Write the whole Exception_Schedule as a client does.
fn write_exceptions(schedule: &mut ScheduleObject, events: &[BACnetSpecialEvent]) {
    let elements = events.iter().map(|e| special_event(e).unwrap()).collect();
    schedule
        .write_property(
            PropertyIdentifier::EXCEPTION_SCHEDULE,
            None,
            PropertyValue::List(elements),
            None,
        )
        .unwrap();
}

/// Write Monday's Weekly_Schedule as a client does.
fn write_monday(schedule: &mut ScheduleObject, entries: &[BACnetTimeValue]) {
    schedule
        .write_property(
            PropertyIdentifier::WEEKLY_SCHEDULE,
            Some(1),
            daily_schedule(entries).unwrap(),
            None,
        )
        .unwrap();
}

/// An action is known by its content (#2882): a write of Exception_Schedule
/// that puts another event first moves the one in effect to index 2, and
/// it is still the same action. A write of Monday that puts an entry before
/// the one in effect moves it in the day's list, and it is the same action
/// too. Under TRUE neither writes the value again.
#[test]
fn an_entry_moved_by_a_write_is_the_same_action() {
    let mut schedule = occupancy(R24, true);
    let holiday = event(mondays(), 5, tv(at(10, 0), real(25.0)));
    write_exceptions(&mut schedule, core::slice::from_ref(&holiday));
    assert_eq!(pass(&mut schedule, monday(), at(10, 30)), Some(real(25.0)));
    assert_eq!(pass(&mut schedule, monday(), at(10, 31)), None);
    let christmas = event(september(25, 5), 3, tv(at(9, 0), real(30.0)));
    write_exceptions(&mut schedule, &[christmas, holiday]);
    assert_eq!(pass(&mut schedule, monday(), at(10, 32)), None);

    let mut schedule = occupancy(R24, true);
    assert_eq!(pass(&mut schedule, monday(), at(8, 30)), Some(real(21.0)));
    write_monday(
        &mut schedule,
        &[
            tv(at(7, 0), real(19.0)),
            tv(at(8, 0), real(21.0)),
            tv(at(12, 0), real(21.0)),
            tv(at(17, 0), real(18.0)),
        ],
    );
    assert_eq!(pass(&mut schedule, monday(), at(8, 31)), None);
}

/// Another event written into the slot of the one in effect is a new
/// action, though its entry starts at the same time with the same value:
/// written again under TRUE only. So is another weekly entry with the same
/// value in place of the one in effect.
#[test]
fn another_entry_in_the_same_place_is_a_new_action() {
    for every in [false, true] {
        let again = every.then_some(real(25.0));
        let mut schedule = occupancy(R24, every);
        write_exceptions(
            &mut schedule,
            &[event(mondays(), 5, tv(at(10, 0), real(25.0)))],
        );
        assert_eq!(pass(&mut schedule, monday(), at(10, 30)), Some(real(25.0)));
        // Monday 14 September itself, at a better priority.
        let today = event(september(14, 1), 4, tv(at(10, 0), real(25.0)));
        write_exceptions(&mut schedule, &[today]);
        assert_eq!(pass(&mut schedule, monday(), at(10, 31)), again, "{every}");
        assert_eq!(pass(&mut schedule, monday(), at(10, 32)), None);

        let mut schedule = occupancy(R24, every);
        assert_eq!(pass(&mut schedule, monday(), at(8, 30)), Some(real(21.0)));
        write_monday(
            &mut schedule,
            &[tv(at(8, 15), real(21.0)), tv(at(17, 0), real(18.0))],
        );
        let again = every.then_some(real(21.0));
        assert_eq!(pass(&mut schedule, monday(), at(8, 31)), again, "{every}");
    }
}

/// Under TRUE a NULL time-value coming into effect is an action (decided
/// for #2853): the second of two NULLs writes Schedule_Default again,
/// though it was in effect already. So does a special event's NULL that
/// hands control back to the weekly entry in effect below it. FALSE writes
/// neither, the value being unchanged.
#[test]
fn a_null_coming_into_effect_is_an_action() {
    for every in [false, true] {
        let mut schedule = occupancy(R24, every);
        schedule
            .set_weekly_schedule(
                0,
                vec![
                    tv(at(8, 0), real(21.0)),
                    tv(at(12, 0), PropertyValue::Null),
                    tv(at(13, 0), PropertyValue::Null),
                ],
            )
            .unwrap();
        assert_eq!(pass(&mut schedule, monday(), at(8, 0)), Some(real(21.0)));
        assert_eq!(pass(&mut schedule, monday(), at(12, 0)), Some(real(18.0)));
        assert_eq!(pass(&mut schedule, monday(), at(12, 59)), None);
        assert_eq!(
            pass(&mut schedule, monday(), at(13, 0)),
            every.then_some(real(18.0)),
            "{every}"
        );
        assert_eq!(pass(&mut schedule, monday(), at(13, 1)), None);

        let mut schedule = occupancy(R24, every);
        let null = tv(at(10, 0), PropertyValue::Null);
        write_exceptions(&mut schedule, &[event(mondays(), 5, null)]);
        assert_eq!(pass(&mut schedule, monday(), at(9, 0)), Some(real(21.0)));
        assert_eq!(
            pass(&mut schedule, monday(), at(10, 0)),
            every.then_some(real(21.0)),
            "{every}"
        );
        assert_eq!(pass(&mut schedule, monday(), at(10, 1)), None);
    }
}
