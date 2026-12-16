use super::*;
use bacnet_objects::audit::{
    AuditLogQueryPage, AuditLogStorage, AuditReporterAuthority, ObjectAuditPolicy,
};
use bacnet_objects::clock::{ClockFrame, ClockReader};
use bacnet_objects::event_enrollment::{EventEnrollmentEvalState, EventEnrollmentMonitoredSource};
use bacnet_objects::host::{AuditPolicyResolution, AuditReporterState};
use bacnet_objects::property_metadata::{
    Datatype, PropertyConformance, PropertyMetadata, PropertyWriteCapability, ValueType,
    has_property, is_array_property, is_list_property, is_writable_property, property_list,
    required_properties,
};
use bacnet_objects::traits::{AuditLog, Clocks, EnrollmentEval, Timed};
use bacnet_types::bitstring::{AuditOperationFlags, BACnetPriorityFilter};
use bacnet_types::constructed::{BACnetAuditLogQueryParameters, BACnetObjectSelector};
use bacnet_types::enums::{AuditOperation, DeviceStatus, ErrorClass, ErrorCode};
use bacnet_types::error::RemoteError;

#[test]
fn typed_device_authority_is_forwarded_without_copying() {
    let device = bacnet_objects::device::DeviceObject::new(Default::default()).unwrap();
    let mut object: Box<dyn BACnetObject> = Box::new(device);
    let original = object
        .device_authority_internal()
        .unwrap()
        .object_identifier();
    let owner =
        bacnet_objects::host::AuditOwnership::for_source(oid(ObjectType::DEVICE, 123), selected());
    source_reporter::install(
        &mut object,
        &owner,
        bacnet_types::protocol_revision::ProtocolRevision::HIGHEST,
    )
    .unwrap();
    let mut forwarded = object.device_authority_internal().unwrap();
    assert_eq!(forwarded.object_identifier(), original);
    forwarded.set_system_status(DeviceStatus::BACKUP_IN_PROGRESS);
    assert_eq!(
        read(object.as_ref(), PropertyIdentifier::SYSTEM_STATUS),
        PropertyValue::Enumerated(DeviceStatus::BACKUP_IN_PROGRESS.to_raw())
    );
}

fn read(object: &dyn BACnetObject, property: PropertyIdentifier) -> PropertyValue {
    object.read_property(property, None).unwrap()
}

fn denied(result: Result<(), Error>) {
    assert!(
        matches!(result, Err(Error::Remote(RemoteError::Error { class, code }))
        if class == ErrorClass::PROPERTY
            && code == ErrorCode::WRITE_ACCESS_DENIED)
    );
}

#[tokio::test]
async fn built_in_configuration_identity_metadata_and_writes_survive_wrapping() {
    let (builder, _peer, _) = node();
    let mut db = database();
    let selectors: Option<Vec<BACnetObjectSelector>> = None;
    let priorities = BACnetPriorityFilter::from_bits(1 << 7);
    let operations = AuditOperationFlags::from_bits(1 << 1).unwrap();
    let original = db.get_mut(&selected()).unwrap();
    original
        .audit_reporter_mut()
        .expect("an Audit Reporter")
        .configure(
            AuditLevel::AUDIT_ALL,
            operations,
            true,
            selectors.clone(),
            priorities,
            None,
        )
        .unwrap();
    let metadata = original.property_metadata().into_owned();
    let properties: Vec<_> = property_list(&metadata).collect();
    let values: Vec<_> = properties
        .iter()
        .filter(|&&p| p != PropertyIdentifier::AUDIT_SOURCE_REPORTER)
        .map(|&p| (p, read(original, p)))
        .collect();
    let reporter_ptr = std::ptr::from_ref(original.audit_reporter().unwrap());
    let status = original.audit_reporter().unwrap().status();
    let mut node = built(builder, db, selected()).await;
    node.start().await.unwrap();
    {
        let mut db = node.database.as_ref().unwrap().write().await;
        // The running source keeps its Reporter in the database.
        assert!(db.check_removable(&selected()).is_err());
        let object = db.get_mut(&selected()).unwrap();
        assert_eq!(object.object_identifier(), selected());
        assert_eq!(object.object_name(), "Reporter-1");
        assert_eq!(object.property_metadata().as_ref(), metadata);
        for (property, expected) in values {
            assert_eq!(read(object, property), expected);
        }
        assert!(std::ptr::eq(reporter_ptr, object.audit_reporter().unwrap()));
        assert!(Arc::ptr_eq(
            &status,
            &object.audit_reporter().unwrap().status()
        ));
        // Role projection belongs to the adapter; the borrowed configuration
        // object remains an ordinary Reporter, not a leaked promotion capability.
        assert_eq!(
            read(
                object.audit_reporter().unwrap(),
                PropertyIdentifier::AUDIT_SOURCE_REPORTER
            ),
            PropertyValue::Boolean(false)
        );
        assert_eq!(
            read(object, PropertyIdentifier::AUDIT_SOURCE_REPORTER),
            PropertyValue::Boolean(true)
        );
        assert!(!is_writable_property(
            &*object,
            PropertyIdentifier::AUDIT_SOURCE_REPORTER
        ));
        denied(object.write_property(
            PropertyIdentifier::AUDIT_SOURCE_REPORTER,
            None,
            PropertyValue::Boolean(false),
            None,
        ));
        assert!(!has_property(
            &object.property_metadata(),
            PropertyIdentifier::MONITORED_OBJECTS
        ));
        assert!(
            object
                .read_property(PropertyIdentifier::MONITORED_OBJECTS, None)
                .is_err()
        );
        object
            .write_property(
                PropertyIdentifier::DESCRIPTION,
                None,
                PropertyValue::CharacterString("kept".into()),
                None,
            )
            .unwrap();
        assert_eq!(
            read(object, PropertyIdentifier::DESCRIPTION),
            PropertyValue::CharacterString("kept".into())
        );
        let before = object
            .property_metadata()
            .iter()
            .map(|row| {
                (
                    row.property_identifier,
                    read(object, row.property_identifier),
                )
            })
            .collect::<Vec<_>>();
        assert!(
            object
                .audit_reporter_mut()
                .expect("an Audit Reporter")
                .configure(
                    AuditLevel::DEFAULT,
                    AuditOperationFlags::empty(),
                    false,
                    None,
                    BACnetPriorityFilter::all(),
                    None,
                )
                .is_err()
        );
        for (property, expected) in before {
            assert_eq!(read(object, property), expected);
        }
        object
            .audit_reporter_mut()
            .expect("an Audit Reporter")
            .configure(
                AuditLevel::AUDIT_CONFIG,
                operations,
                false,
                None,
                BACnetPriorityFilter::all(),
                None,
            )
            .unwrap();
        assert_eq!(
            read(object, PropertyIdentifier::AUDIT_LEVEL),
            PropertyValue::Enumerated(AuditLevel::AUDIT_CONFIG.to_raw())
        );
        assert!(!has_property(
            &object.property_metadata(),
            PropertyIdentifier::MONITORED_OBJECTS
        ));
        object
            .audit_reporter_mut()
            .expect("an Audit Reporter")
            .configure(
                AuditLevel::NONE,
                operations,
                true,
                None,
                BACnetPriorityFilter::empty(),
                None,
            )
            .unwrap();
        assert_eq!(
            read(object, PropertyIdentifier::AUDIT_LEVEL),
            PropertyValue::Enumerated(AuditLevel::NONE.to_raw())
        );
        assert_eq!(
            read(object, PropertyIdentifier::AUDIT_SOURCE_REPORTER),
            PropertyValue::Boolean(true)
        );
    }
    node.stop().await.unwrap();
}

const CUSTOM: PropertyIdentifier = PropertyIdentifier::from_raw(5000);

#[derive(Default)]
struct Calls {
    clock_bindings: AtomicUsize,
    reporter_lends: AtomicUsize,
}

impl ClockReader for Calls {
    fn read_clock(&self) -> Option<ClockFrame> {
        None
    }
}

// A custom Reporter implements the same complete configuration contract as the
// built-in object; wrapping must preserve its override and all typed settings.
// trait_tests checks that each method reaches the wrapped object.
struct ExtendedReporter {
    reporter: AuditReporterObject,
    calls: Arc<Calls>,
    value: u64,
    eval: EventEnrollmentEvalState,
    source: Option<EventEnrollmentMonitoredSource>,
}

impl BACnetObject for ExtendedReporter {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.reporter.object_identifier()
    }
    fn object_name(&self) -> &str {
        self.reporter.object_name()
    }
    fn audit_reporter(&self) -> Option<&AuditReporterObject> {
        Some(&self.reporter)
    }
    // Configuration goes through the Reporter's own authority, so the custom
    // object sees each one as a lend.
    fn audit_reporter_mut(&mut self) -> Option<AuditReporterAuthority<'_>> {
        self.calls.reporter_lends.fetch_add(1, Ordering::SeqCst);
        self.reporter.audit_reporter_mut()
    }
    fn read_property(
        &self,
        p: PropertyIdentifier,
        index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        if p == CUSTOM {
            Ok(PropertyValue::Unsigned(self.value))
        } else {
            self.reporter.read_property(p, index)
        }
    }
    fn write_property(
        &mut self,
        p: PropertyIdentifier,
        index: Option<u32>,
        value: PropertyValue,
        priority: Option<u8>,
    ) -> Result<(), Error> {
        if p == CUSTOM {
            assert_eq!(index, Some(3));
            assert_eq!(priority, Some(7));
            let PropertyValue::Unsigned(value) = value else {
                panic!("wrong value")
            };
            self.value = value;
            Ok(())
        } else {
            self.reporter.write_property(p, index, value, priority)
        }
    }
    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        let mut rows = self.reporter.property_metadata().into_owned();
        rows.push(
            PropertyMetadata::new(
                CUSTOM,
                PropertyConformance::RequiredWrite,
                None,
                PropertyWriteCapability::Always,
            )
            .with_value_type(ValueType::array(Datatype::Unsigned)),
        );
        Cow::Owned(rows)
    }
    fn timed(&mut self) -> Option<&mut dyn Timed> {
        Some(self)
    }
    fn enrollment_eval(&self) -> Option<&dyn EnrollmentEval> {
        Some(self)
    }
    fn enrollment_eval_mut(&mut self) -> Option<&mut dyn EnrollmentEval> {
        Some(self)
    }
    fn audit_log(&self) -> Option<&dyn AuditLog> {
        Some(self)
    }
    fn audit_log_mut(&mut self) -> Option<&mut dyn AuditLog> {
        Some(self)
    }
}

impl AuditLog for ExtendedReporter {
    fn storage(&self) -> &dyn AuditLogStorage {
        self
    }
}

impl EnrollmentEval for ExtendedReporter {
    fn eval_state(&self) -> EventEnrollmentEvalState {
        self.eval.clone()
    }
    fn set_eval_state(&mut self, state: EventEnrollmentEvalState) -> Result<(), Error> {
        self.eval = state;
        Ok(())
    }
    fn eval_source(&self) -> Option<Option<EventEnrollmentMonitoredSource>> {
        Some(self.source)
    }
    fn set_eval_source(
        &mut self,
        source: Option<EventEnrollmentMonitoredSource>,
    ) -> Result<(), Error> {
        self.source = source;
        Ok(())
    }
}

impl Timed for ExtendedReporter {
    fn bind_clocks(&mut self, _: &Clocks) {
        self.calls.clock_bindings.fetch_add(1, Ordering::SeqCst);
    }
}

impl AuditLogStorage for ExtendedReporter {
    fn query(
        &self,
        _: &BACnetAuditLogQueryParameters,
        _: Option<u64>,
        _: u16,
    ) -> AuditLogQueryPage {
        AuditLogQueryPage {
            records: vec![],
            no_more_items: false,
        }
    }

    fn retained_records(
        &self,
    ) -> &std::collections::VecDeque<bacnet_types::constructed::BACnetAuditLogRecordResult> {
        static EMPTY: std::collections::VecDeque<
            bacnet_types::constructed::BACnetAuditLogRecordResult,
        > = std::collections::VecDeque::new();
        &EMPTY
    }
}

/// How many times a node's server binds the clocks of an
/// [`ExtendedReporter`] in its database as it starts, with no source Audit
/// Reporter selected: the binds the test below allows beside the source
/// Audit's, which are none. (Before #2617 PR 5b it ran on a client-only
/// node, which had no server to bind them.)
async fn server_clock_binds() -> usize {
    let calls = Arc::new(Calls::default());
    let mut db = database();
    db.add(Box::new(ExtendedReporter {
        reporter: AuditReporterObject::new(1, "Custom Reporter").unwrap(),
        calls: calls.clone(),
        value: 7,
        eval: EventEnrollmentEvalState::default(),
        source: None,
    }))
    .unwrap();
    let before = calls.clock_bindings.load(Ordering::SeqCst);
    let (builder, _peer, _) = node();
    let mut node = builder.database(db).build().await.unwrap();
    node.start().await.unwrap();
    let binds = calls.clock_bindings.load(Ordering::SeqCst) - before;
    node.stop().await.unwrap();
    binds
}

#[tokio::test]
async fn custom_capabilities_clocks_indexes_and_private_state_are_retained() {
    let server_binds = server_clock_binds().await;
    let (builder, _peer, _) = node();
    let calls = Arc::new(Calls::default());
    let monitored = (target(), PropertyIdentifier::DESCRIPTION, None);
    let mut db = database();
    db.add(Box::new(ExtendedReporter {
        reporter: AuditReporterObject::new(1, "Custom Reporter").unwrap(),
        calls: calls.clone(),
        value: 7,
        eval: EventEnrollmentEvalState::default(),
        source: Some(monitored),
    }))
    .unwrap();
    db.set_clock_reader(Some(calls.clone()));
    db.set_monotonic_clock(Some(Arc::new(|| Duration::from_secs(99))));
    db.set_enrollment_eval_state_invalidated(selected(), true);
    db.set_enrollment_eval_source(selected(), Some(monitored));
    let mut objects = db.list_objects();
    objects.sort_by_key(|oid| (oid.object_type().to_raw(), oid.instance_number()));
    let mut reporters = db.find_by_type(ObjectType::AUDIT_REPORTER);
    reporters.sort_by_key(|oid| oid.instance_number());
    let clock_binds = calls.clock_bindings.load(Ordering::SeqCst);
    let capability = std::ptr::from_ref(db.get(&selected()).unwrap().audit_reporter().unwrap());
    let storage = std::ptr::from_ref(
        db.get(&selected())
            .unwrap()
            .audit_log()
            .map(|log| log.storage())
            .unwrap(),
    )
    .cast::<()>();
    let mut node = built(builder, db, selected()).await;
    node.start().await.unwrap();
    {
        let mut db = node.database.as_ref().unwrap().write().await;
        let mut after = db.list_objects();
        after.sort_by_key(|oid| (oid.object_type().to_raw(), oid.instance_number()));
        assert_eq!(after, objects);
        let mut after = db.find_by_type(ObjectType::AUDIT_REPORTER);
        after.sort_by_key(|oid| oid.instance_number());
        assert_eq!(after, reporters);
        assert_eq!(
            db.find_by_name("Custom Reporter")
                .unwrap()
                .object_identifier(),
            selected()
        );
        assert!(db.find_by_name("Reporter-1").is_none());
        assert!(
            db.check_name_available(&target(), "Custom Reporter")
                .is_err()
        );
        assert!(db.enrollment_eval_state_invalidated(&selected()));
        assert_eq!(db.enrollment_eval_source(&selected()), Some(monitored));
        assert_eq!(
            calls.clock_bindings.load(Ordering::SeqCst),
            clock_binds + server_binds,
            "the source Audit binds no clock of its own"
        );
        assert!(db.check_removable(&selected()).is_err());
        let object = db.get_mut(&selected()).unwrap();
        assert!(std::ptr::eq(capability, object.audit_reporter().unwrap()));
        assert_eq!(
            storage,
            std::ptr::from_ref(object.audit_log().map(|log| log.storage()).unwrap()).cast::<()>()
        );
        assert_eq!(object.object_name(), "Custom Reporter");
        assert_eq!(object.object_identifier(), selected());
        let rows = object.property_metadata();
        assert!(has_property(&rows, CUSTOM));
        assert!(required_properties(&rows).any(|p| p == CUSTOM));
        assert!(is_array_property(&*object, CUSTOM));
        assert!(!is_list_property(&*object, CUSTOM));
        assert!(is_writable_property(&*object, CUSTOM));
        assert_eq!(read(object, CUSTOM), PropertyValue::Unsigned(7));
        object
            .write_property(CUSTOM, Some(3), PropertyValue::Unsigned(42), Some(7))
            .unwrap();
        assert_eq!(read(object, CUSTOM), PropertyValue::Unsigned(42));
        object
            .write_property(CUSTOM, Some(3), PropertyValue::Unsigned(7), Some(7))
            .unwrap();
        assert_eq!(read(object, CUSTOM), PropertyValue::Unsigned(7));
        let operations = AuditOperationFlags::from_bits((1 << 1) | (1 << 63)).unwrap();
        let priorities = BACnetPriorityFilter::from_bits(1 << 7);
        object
            .audit_reporter_mut()
            .expect("an Audit Reporter")
            .configure(
                AuditLevel::AUDIT_ALL,
                operations,
                true,
                None,
                priorities,
                None,
            )
            .unwrap();
        assert_eq!(calls.reporter_lends.load(Ordering::SeqCst), 1);
        assert_eq!(
            read(object, PropertyIdentifier::AUDIT_LEVEL),
            PropertyValue::Enumerated(AuditLevel::AUDIT_ALL.to_raw())
        );
        assert_eq!(
            read(object, PropertyIdentifier::ISSUE_CONFIRMED_NOTIFICATIONS),
            PropertyValue::Boolean(true)
        );
        let reporter = object.audit_reporter().unwrap();
        assert!(reporter.configuration().monitors(target()));
        assert!(reports_write(
            reporter,
            PropertyIdentifier::PRESENT_VALUE,
            Some(8)
        ));
        assert!(!reports_write(
            reporter,
            PropertyIdentifier::PRESENT_VALUE,
            Some(16)
        ));
        let before = object
            .property_metadata()
            .iter()
            .map(|row| {
                (
                    row.property_identifier,
                    read(object, row.property_identifier),
                )
            })
            .collect::<Vec<_>>();
        assert!(
            object
                .audit_reporter_mut()
                .expect("an Audit Reporter")
                .configure(
                    AuditLevel::DEFAULT,
                    AuditOperationFlags::empty(),
                    false,
                    None,
                    BACnetPriorityFilter::all(),
                    None,
                )
                .is_err()
        );
        assert_eq!(calls.reporter_lends.load(Ordering::SeqCst), 2);
        for (property, expected) in before {
            assert_eq!(read(object, property), expected);
        }
        object
            .audit_reporter_mut()
            .expect("an Audit Reporter")
            .configure(
                AuditLevel::NONE,
                operations,
                false,
                None,
                BACnetPriorityFilter::all(),
                None,
            )
            .unwrap();
        assert_eq!(calls.reporter_lends.load(Ordering::SeqCst), 3);
        assert!(!has_property(
            &object.property_metadata(),
            PropertyIdentifier::MONITORED_OBJECTS
        ));
        assert_eq!(
            read(object, PropertyIdentifier::AUDIT_SOURCE_REPORTER),
            PropertyValue::Boolean(true)
        );
    }
    node.stop().await.unwrap();
}

#[path = "source_reporter_intrinsic_tests.rs"]
mod intrinsic;

#[path = "source_reporter_life_safety_tests.rs"]
mod life_safety;

#[path = "source_reporter_policy_tests.rs"]
mod object_policy;

#[path = "source_reporter_schedule_tests.rs"]
mod schedule;

/// Whether `reporter` reports a WRITE of `property`, on an object with no
/// Audit policy of its own.
fn reports_write(
    reporter: &AuditReporterObject,
    property: PropertyIdentifier,
    priority: Option<u8>,
) -> bool {
    ObjectAuditPolicy::default()
        .effective(&reporter.configuration())
        .reports(AuditOperation::WRITE, Some(property), priority)
}
