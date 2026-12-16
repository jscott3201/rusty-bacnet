use super::*;
use crate::analog::AnalogValueObject;
use crate::clock::{ClockFrame, ClockReader};
use crate::host::HostedDatabase;
use crate::property_metadata::PropertyMetadata;
use crate::trend::TrendLogObject;
use bacnet_types::constructed::BACnetDeviceObjectPropertyReference;
use bacnet_types::enums::EngineeringUnits;
use bacnet_types::error::Error;
use bacnet_types::primitives::{Date, Time};
use std::sync::{Arc, Mutex};

#[path = "acquisition_tests.rs"]
mod acquisition_tests;
#[path = "alignment_tests.rs"]
mod alignment_tests;
#[path = "any_value_tests.rs"]
mod any_value_tests;
#[path = "cov_tests.rs"]
mod cov_tests;
#[path = "member_tests.rs"]
mod member_tests;
#[path = "multiple_tests.rs"]
mod multiple_tests;
#[path = "trend_log_tests.rs"]
mod trend_log_tests;

struct WallClock(Mutex<Option<ClockFrame>>);
impl ClockReader for WallClock {
    fn read_clock(&self) -> Option<ClockFrame> {
        *self.0.lock().unwrap()
    }
}
fn frame() -> ClockFrame {
    ClockFrame {
        local_date: Date {
            year: 124,
            month: 2,
            day: 29,
            day_of_week: 4,
        },
        local_time: Time {
            hour: 12,
            minute: 0,
            second: 0,
            hundredths: 37,
        },
        utc_offset: 0,
        daylight_savings_status: false,
    }
}
fn target() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap()
}
fn trend(interval: u32, capacity: u32) -> TrendLogObject {
    let mut trend = TrendLogObject::new(1, "Trend", capacity).unwrap();
    trend
        .set_log_device_object_property(Some(BACnetDeviceObjectPropertyReference {
            object_identifier: target(),
            property_identifier: P::PRESENT_VALUE.to_raw(),
            property_array_index: None,
            device_identifier: None,
        }))
        .unwrap();
    trend
        .write_property(
            P::LOG_INTERVAL,
            None,
            PropertyValue::Unsigned(u64::from(interval)),
            None,
        )
        .unwrap();
    trend
}
fn fixture(
    interval: u32,
) -> (
    ObjectDatabase,
    ObjectIdentifier,
    Arc<Mutex<Duration>>,
    Arc<WallClock>,
) {
    let time = Arc::new(Mutex::new(Duration::ZERO));
    let clock = Arc::new(WallClock(Mutex::new(Some(frame()))));
    let mut db = ObjectDatabase::new();
    let source = time.clone();
    db.set_monotonic_clock(Some(Arc::new(move || *source.lock().unwrap())));
    db.set_clock_reader(Some(clock.clone()));
    db.add(Box::new(
        AnalogValueObject::new(1, "AV", EngineeringUnits::NO_UNITS).unwrap(),
    ))
    .unwrap();
    let object = trend(interval, 16);
    let oid = object.object_identifier();
    db.add(Box::new(object)).unwrap();
    (db, oid, time, clock)
}
fn count(db: &ObjectDatabase, oid: ObjectIdentifier) -> u64 {
    let PropertyValue::Unsigned(count) = db
        .get(&oid)
        .unwrap()
        .read_property(P::TOTAL_RECORD_COUNT, None)
        .unwrap()
    else {
        panic!()
    };
    count
}
fn write(db: &mut ObjectDatabase, oid: ObjectIdentifier, p: P, value: PropertyValue) {
    db.get_mut(&oid)
        .unwrap()
        .write_property(p, None, value, None)
        .unwrap();
}

#[test]
fn hundredth_intervals_are_exact_and_late_wakes_do_not_catch_up() {
    for raw in [1, 50, 100, 150, u32::MAX] {
        let (mut db, oid, time, _) = fixture(raw);
        let interval = Duration::from_millis(u64::from(raw) * 10);
        assert_eq!(db.poll_trend_logs(), interval.min(RECONCILE));
        assert_eq!(count(&db, oid), 1);
        *time.lock().unwrap() = interval - Duration::from_nanos(1);
        assert_eq!(db.poll_trend_logs(), Duration::from_nanos(1));
        assert_eq!(count(&db, oid), 1);
        *time.lock().unwrap() = interval;
        db.poll_trend_logs();
        assert_eq!(count(&db, oid), 2);
        *time.lock().unwrap() = interval * 10;
        db.poll_trend_logs();
        assert_eq!(count(&db, oid), 3);
        db.poll_trend_logs();
        assert_eq!(count(&db, oid), 3);
        assert_eq!(db.trend_poll.0[&oid].last_success, Some(interval * 10));
    }
}

#[test]
fn full_width_time_uses_saturating_elapsed_without_overflow_or_spin() {
    let (mut db, oid, time, _) = fixture(u32::MAX);
    *time.lock().unwrap() = Duration::MAX;
    assert_eq!(db.poll_trend_logs(), RECONCILE);
    assert_eq!(db.poll_trend_logs(), RECONCILE);
    assert_eq!(count(&db, oid), 1);
    *time.lock().unwrap() = Duration::ZERO;
    assert_eq!(db.poll_trend_logs(), RECONCILE);
    assert_eq!(count(&db, oid), 1);
}

#[test]
fn lifecycle_and_configuration_changes_reset_owned_schedule() {
    let (mut db, oid, _, _) = fixture(u32::MAX);
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 1);
    let removed = db.remove(&oid).unwrap().unwrap();
    assert!(!db.trend_poll.0.contains_key(&oid));
    db.add(removed).unwrap();
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 2);
    db.add(Box::new(trend(u32::MAX, 16))).unwrap();
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 1);
    write(&mut db, oid, P::LOG_INTERVAL, PropertyValue::Unsigned(50));
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 2);
    // TRIGGERED without a Trigger leaves it unpolled.
    write(&mut db, oid, P::LOGGING_TYPE, PropertyValue::Enumerated(2));
    db.poll_trend_logs();
    assert!(!db.trend_poll.0.contains_key(&oid));
    write(&mut db, oid, P::LOGGING_TYPE, PropertyValue::Enumerated(0));
    write(&mut db, oid, P::LOG_INTERVAL, PropertyValue::Unsigned(50));
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 3);
}

#[test]
fn structural_callback_retires_schedule_on_error_and_unwind() {
    let (mut db, oid, _, _) = fixture(u32::MAX);
    for panic_after in [false, true] {
        db.poll_trend_logs();
        assert!(db.trend_poll.0.contains_key(&oid));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            db.with_object_adapter(&oid, |slot| -> Result<(), Error> {
                *slot = Box::new(trend(u32::MAX, 16));
                if panic_after {
                    panic!("after structural mutation")
                }
                Err(Error::invalid_argument("after structural mutation"))
            })
        }));
        assert_eq!(outcome.is_err(), panic_after);
        assert!(!db.trend_poll.0.contains_key(&oid));
        assert_eq!(db.find_by_name("Trend").unwrap().object_identifier(), oid);
        assert_eq!(db.find_by_type(ObjectType::TREND_LOG), vec![oid]);
        db.poll_trend_logs();
        assert_eq!(count(&db, oid), 1);
    }
}

#[test]
fn invalid_clock_retries_after_backoff_without_advancing_last_success() {
    let (mut db, oid, time, clock) = fixture(1);
    db.poll_trend_logs();
    *time.lock().unwrap() = Duration::from_millis(10);
    *clock.0.lock().unwrap() = None;
    assert_eq!(db.poll_trend_logs(), RECONCILE);
    assert_eq!(count(&db, oid), 1);
    assert_eq!(db.trend_poll.0[&oid].last_success, Some(Duration::ZERO));
    *clock.0.lock().unwrap() = Some(frame());
    *time.lock().unwrap() = Duration::from_millis(109);
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 1);
    *time.lock().unwrap() = Duration::from_millis(110);
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 2);
}

#[test]
fn mandatory_status_failure_retries_and_accepted_noops_keep_cadence() {
    let (mut db, oid, time, _) = fixture(1);
    let mut object = trend(1, 1);
    object
        .write_property(P::STOP_WHEN_FULL, None, PropertyValue::Boolean(true), None)
        .unwrap();
    db.add(Box::new(object)).unwrap();
    struct OneFrame(std::sync::atomic::AtomicBool);
    impl ClockReader for OneFrame {
        fn read_clock(&self) -> Option<ClockFrame> {
            self.0
                .swap(false, std::sync::atomic::Ordering::SeqCst)
                .then(frame)
        }
    }
    db.set_clock_reader(Some(Arc::new(OneFrame(
        std::sync::atomic::AtomicBool::new(true),
    ))));
    assert_eq!(db.poll_trend_logs(), RECONCILE);
    assert_eq!(count(&db, oid), 0);
    assert_eq!(db.trend_poll.0[&oid].last_success, None);
    db.set_clock_reader(Some(Arc::new(WallClock(Mutex::new(Some(frame()))))));
    *time.lock().unwrap() = RECONCILE;
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 1); // Mandatory LOG_DISABLED, not ordinary sample.
    *time.lock().unwrap() += Duration::from_millis(10);
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 1); // Accepted disabled no-op advances schedule.
    assert_eq!(
        db.trend_poll.0[&oid].last_success,
        Some(Duration::from_millis(110))
    );
    db.add(Box::new(trend(1, 0))).unwrap();
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 1); // Accepted count-only success.
    assert_eq!(
        db.get(&oid)
            .unwrap()
            .read_property(P::RECORD_COUNT, None)
            .unwrap(),
        PropertyValue::Unsigned(0)
    );
}

struct ConfigurableTrend {
    inner: Box<dyn BACnetObject>,
    reference: Arc<Mutex<PropertyValue>>,
    mode: Arc<std::sync::atomic::AtomicU32>,
}
impl BACnetObject for ConfigurableTrend {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.inner.object_identifier()
    }
    fn object_name(&self) -> &str {
        self.inner.object_name()
    }
    fn property_metadata(&self) -> std::borrow::Cow<'_, [PropertyMetadata]> {
        self.inner.property_metadata()
    }
    fn check_claim(
        &self,
        claimed: bacnet_types::protocol_revision::ProtocolRevision,
    ) -> Result<(), bacnet_types::protocol_revision::RevisionError> {
        self.inner.check_claim(claimed)
    }
    fn tell_claim(
        &mut self,
        claimed: bacnet_types::protocol_revision::ProtocolRevision,
        token: &crate::traits::ClaimToken,
    ) -> Result<(), bacnet_types::protocol_revision::RevisionError> {
        self.inner.tell_claim(claimed, token)
    }
    fn read_property(&self, property: P, index: Option<u32>) -> Result<PropertyValue, Error> {
        if property == P::LOG_DEVICE_OBJECT_PROPERTY {
            return Ok(self.reference.lock().unwrap().clone());
        }
        if property == P::LOGGING_TYPE {
            return Ok(PropertyValue::Enumerated(
                self.mode.load(std::sync::atomic::Ordering::SeqCst),
            ));
        }
        self.inner.read_property(property, index)
    }
    fn write_property(
        &mut self,
        p: P,
        i: Option<u32>,
        v: PropertyValue,
        priority: Option<u8>,
    ) -> Result<(), Error> {
        self.inner.write_property(p, i, v, priority)
    }
    fn timed(&mut self) -> Option<&mut dyn crate::traits::Timed> {
        self.inner.timed()
    }
    fn log_buffer(&self) -> Option<&dyn crate::traits::LogBuffer> {
        Some(self)
    }
    fn log_buffer_mut(&mut self) -> Option<&mut dyn crate::traits::LogBuffer> {
        Some(self)
    }
}

/// The trend insertion hook and the paged buffer, as before #2179; no
/// identities and no window refresh, which keep their defaults.
impl crate::traits::LogBuffer for ConfigurableTrend {
    fn record_identities(&self) -> Vec<crate::log_buffer::LogRecordIdentity> {
        Vec::new()
    }
    fn buffer_records(&self) -> Option<&dyn crate::log_buffer::LogBufferRecords> {
        self.inner.log_buffer()?.buffer_records()
    }
    fn add_trend_record(&mut self, record: BACnetLogRecord) -> Result<(), Error> {
        self.inner
            .log_buffer_mut()
            .unwrap()
            .add_trend_record(record)
    }
}

#[test]
fn full_reference_and_logging_mode_changes_retire_previous_selection() {
    use std::sync::atomic::{AtomicU32, Ordering};
    let (mut db, oid, _, _) = fixture(u32::MAX);
    let reference = Arc::new(Mutex::new(
        db.get(&oid)
            .unwrap()
            .read_property(P::LOG_DEVICE_OBJECT_PROPERTY, None)
            .unwrap(),
    ));
    let mode = Arc::new(AtomicU32::new(0));
    let inner = db.remove(&oid).unwrap().unwrap();
    db.add(Box::new(ConfigurableTrend {
        inner,
        reference: reference.clone(),
        mode: mode.clone(),
    }))
    .unwrap();
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 1);
    for (number, changed) in [
        BACnetDeviceObjectPropertyReference::new_local(target(), P::DESCRIPTION.to_raw()),
        BACnetDeviceObjectPropertyReference::new_local(target(), P::DESCRIPTION.to_raw())
            .with_index(3),
        BACnetDeviceObjectPropertyReference::new_local(
            ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 2).unwrap(),
            P::PRESENT_VALUE.to_raw(),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        *reference.lock().unwrap() = crate::device_reference::reference_value(&changed);
        db.poll_trend_logs();
        assert_eq!(count(&db, oid), number as u64 + 2);
    }
    // A missing target logs the failure a read of it reports (#1183).
    assert_eq!(
        last_datum(&db, oid),
        failure(ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT)
    );
    // TRIGGERED without a Trigger retires the schedule.
    mode.store(2, Ordering::SeqCst);
    db.poll_trend_logs();
    assert!(!db.trend_poll.0.contains_key(&oid));
    assert_eq!(count(&db, oid), 4);
    mode.store(0, Ordering::SeqCst);
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 5);
    // COV (#1480) is a new selection: it logs the value at once.
    mode.store(1, Ordering::SeqCst);
    db.poll_trend_logs();
    assert!(matches!(
        db.trend_poll.0[&oid].configuration.mode,
        Mode::Cov { .. }
    ));
    assert_eq!(count(&db, oid), 6);
}

#[test]
fn slow_acquisition_anchors_success_to_completion_and_yields_when_other_logs_are_due() {
    let (mut db, oid, time, _) = fixture(1);
    struct SlowClock(Arc<Mutex<Duration>>);
    impl ClockReader for SlowClock {
        fn read_clock(&self) -> Option<ClockFrame> {
            *self.0.lock().unwrap() += Duration::from_millis(100);
            Some(frame())
        }
    }
    db.set_clock_reader(Some(Arc::new(SlowClock(time.clone()))));
    assert_eq!(db.poll_trend_logs(), Duration::from_millis(10));
    assert_eq!(
        db.trend_poll.0[&oid].last_success,
        Some(Duration::from_millis(100))
    );
    assert_eq!(count(&db, oid), 1);
    assert_eq!(db.poll_trend_logs(), Duration::from_millis(10));
    assert_eq!(count(&db, oid), 1);
    let mut second = TrendLogObject::new(2, "Second", 8).unwrap();
    second
        .set_log_device_object_property(Some(BACnetDeviceObjectPropertyReference {
            object_identifier: target(),
            property_identifier: P::PRESENT_VALUE.to_raw(),
            property_array_index: None,
            device_identifier: None,
        }))
        .unwrap();
    second
        .write_property(P::LOG_INTERVAL, None, PropertyValue::Unsigned(1), None)
        .unwrap();
    db.add(Box::new(second)).unwrap();
    *time.lock().unwrap() = Duration::from_millis(110);
    assert_eq!(db.poll_trend_logs(), Duration::from_millis(1));
}

#[test]
fn idle_reconciliation_and_max_interval_failure_backoff_are_bounded() {
    let (mut db, oid, time, clock) = fixture(u32::MAX);
    *clock.0.lock().unwrap() = None;
    assert_eq!(db.poll_trend_logs(), RECONCILE);
    assert_eq!(count(&db, oid), 0);
    *clock.0.lock().unwrap() = Some(frame());
    *time.lock().unwrap() = Duration::from_millis(99);
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 0);
    *time.lock().unwrap() = Duration::from_millis(100);
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 1);
    db.set_monotonic_clock(Some(Arc::new(|| Duration::ZERO)));
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 2);
    db.remove(&oid).unwrap();
    assert!(db.trend_poll.0.is_empty());
    assert_eq!(db.poll_trend_logs(), RECONCILE);
}

/// The datum of `oid`'s newest Log_Buffer record, decoded from the framed
/// record ReadRange serves.
fn last_datum(db: &ObjectDatabase, oid: ObjectIdentifier) -> LogDatum {
    let records = db
        .get(&oid)
        .unwrap()
        .log_buffer()
        .and_then(|log| log.buffer_records())
        .unwrap();
    let index = records.record_count().checked_sub(1).expect("a record");
    let mut bytes = BytesMut::new();
    records.encode_record(index, &mut bytes);
    let (record, end) = bacnet_encoding::constructed::decode_log_record(&bytes, 0).unwrap();
    assert_eq!(end, bytes.len());
    record.log_datum
}

/// A failure datum.
fn failure(class: ErrorClass, code: ErrorCode) -> LogDatum {
    LogDatum::Failure {
        error_class: class,
        error_code: code,
    }
}

/// The fixture with AV-1 at 42.5, `local_devices` added, and the Trend Log's
/// reference to AV-1 qualified by `device`.
fn qualified_fixture(
    local_devices: &[u32],
    device: Option<u32>,
) -> (ObjectDatabase, ObjectIdentifier) {
    let (mut db, oid, _, _) = fixture(u32::MAX);
    let mut av = AnalogValueObject::new(1, "AV", EngineeringUnits::NO_UNITS).unwrap();
    av.set_relinquish_default(42.5).unwrap();
    db.remove(&target()).unwrap();
    db.add(Box::new(av)).unwrap();
    for &instance in local_devices {
        db.add(Box::new(
            crate::device::DeviceObject::new(crate::device::DeviceConfig {
                identity: crate::DeviceIdentity::new(instance, 0)
                    .expect("valid Device identity")
                    .with_name(format!("Device-{instance}")),
                ..Default::default()
            })
            .unwrap(),
        ))
        .unwrap();
    }
    let mut object = trend(u32::MAX, 16);
    object
        .set_log_device_object_property(Some(BACnetDeviceObjectPropertyReference {
            object_identifier: target(),
            property_identifier: P::PRESENT_VALUE.to_raw(),
            property_array_index: None,
            device_identifier: device
                .map(|instance| ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap()),
        }))
        .unwrap();
    db.add(Box::new(object)).unwrap();
    (db, oid)
}

#[test]
fn a_reference_naming_another_device_logs_a_failure_never_the_local_object() {
    let unsupported = failure(
        ErrorClass::PROPERTY,
        ErrorCode::OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED,
    );
    // Device 200 is not this device, though AV-1 exists here. With no Device
    // at all nothing names this device, and with two the lower one is it.
    for (local_devices, named) in [(&[100][..], 200), (&[], 100), (&[100, 200], 200)] {
        let (mut db, oid) = qualified_fixture(local_devices, Some(named));
        db.poll_trend_logs();
        assert_eq!(count(&db, oid), 1);
        assert_eq!(last_datum(&db, oid), unsupported, "{local_devices:?}");
        // The failure is logged at the configured interval, not retried.
        assert!(db.trend_poll.0[&oid].last_success.is_some());
        assert_eq!(db.trend_poll.0[&oid].retry_completed, None);
    }
}

#[test]
fn a_reference_naming_this_device_logs_the_local_value() {
    for local_devices in [&[100][..], &[100, 200]] {
        let (mut db, oid) = qualified_fixture(local_devices, Some(100));
        db.poll_trend_logs();
        assert_eq!(last_datum(&db, oid), LogDatum::RealValue(42.5));
    }
}

/// Bound to Device 100, as a server binds its identity's Device, the
/// database keeps logging a reference naming it once a lower Device 50 is
/// added, and treats one naming Device 50 as another device's (#2227).
#[test]
fn a_reference_naming_the_bound_device_stays_local_beside_a_lower_one() {
    let lower = |db: &mut ObjectDatabase| {
        db.add(Box::new(
            crate::device::DeviceObject::new(crate::device::DeviceConfig {
                identity: crate::DeviceIdentity::new(50, 0)
                    .unwrap()
                    .with_name("Device-50"),
                ..Default::default()
            })
            .unwrap(),
        ))
        .unwrap();
    };
    let device_100 = ObjectIdentifier::new(ObjectType::DEVICE, 100).unwrap();
    for (named, logged) in [
        (100, LogDatum::RealValue(42.5)),
        (
            50,
            failure(
                ErrorClass::PROPERTY,
                ErrorCode::OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED,
            ),
        ),
    ] {
        let (mut db, oid) = qualified_fixture(&[100], Some(named));
        db.bind_local_device(Some(device_100));
        lower(&mut db);
        db.poll_trend_logs();
        assert_eq!(last_datum(&db, oid), logged, "naming Device {named}");
    }
}

#[test]
fn a_reference_without_a_device_logs_the_local_value() {
    for local_devices in [&[][..], &[100]] {
        let (mut db, oid) = qualified_fixture(local_devices, None);
        db.poll_trend_logs();
        assert_eq!(last_datum(&db, oid), LogDatum::RealValue(42.5));
    }
}

#[test]
fn a_failed_local_read_logs_the_read_error() {
    let (mut db, oid, _, _) = fixture(u32::MAX);
    let mut object = trend(u32::MAX, 16);
    object
        .set_log_device_object_property(Some(BACnetDeviceObjectPropertyReference {
            object_identifier: target(),
            property_identifier: P::LOG_BUFFER.to_raw(),
            property_array_index: None,
            device_identifier: None,
        }))
        .unwrap();
    db.add(Box::new(object)).unwrap();
    db.poll_trend_logs();
    assert_eq!(
        last_datum(&db, oid),
        failure(ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY)
    );
}

#[test]
fn a_device_member_that_is_not_an_identifier_is_not_polled() {
    use std::sync::atomic::AtomicU32;
    let (mut db, oid, _, _) = fixture(u32::MAX);
    let inner = db.remove(&oid).unwrap().unwrap();
    db.add(Box::new(ConfigurableTrend {
        inner,
        reference: Arc::new(Mutex::new(PropertyValue::List(vec![
            PropertyValue::ObjectIdentifier(target()),
            PropertyValue::Unsigned(P::PRESENT_VALUE.to_raw().into()),
            PropertyValue::Null,
            PropertyValue::Unsigned(100),
        ]))),
        mode: Arc::new(AtomicU32::new(0)),
    }))
    .unwrap();
    db.poll_trend_logs();
    assert_eq!(count(&db, oid), 0);
    assert!(!db.trend_poll.0.contains_key(&oid));
}
