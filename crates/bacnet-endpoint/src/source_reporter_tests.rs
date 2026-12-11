//! Complete source ownership preflight, projection and retry boundaries.

use super::*;
use crate::Node;
use bacnet_objects::audit::AuditReporterObject;
use bacnet_objects::property_metadata::PropertyMetadata;
use bacnet_objects::traits::BACnetObject;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::{SendMode, TestTransport};
use bacnet_types::enums::{AuditLevel, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use std::borrow::Cow;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

#[derive(Default)]
struct Observations {
    starts: AtomicUsize,
    stops: AtomicUsize,
    sends: AtomicUsize,
    bip_reads: AtomicUsize,
}

/// `inner` behind a transport that counts starts, stops, sends and reads of
/// its B/IP broadcast endpoint in `observed`. That endpoint is an unrelated
/// placeholder before start; the started link's is a fact learned
/// post-start, which the source routes then recheck.
fn observed_transport(inner: LoopbackTransport, observed: Arc<Observations>) -> TestTransport {
    let (on_start, on_stop, on_send, on_read) = (
        Arc::clone(&observed),
        Arc::clone(&observed),
        Arc::clone(&observed),
        observed,
    );
    TestTransport::builder()
        .inner(inner)
        .unicast(SendMode::Forward)
        .broadcast(SendMode::Forward)
        .on_start(move || {
            on_start.starts.fetch_add(1, Ordering::SeqCst);
        })
        .before_stop(move || {
            on_stop.stops.fetch_add(1, Ordering::SeqCst);
            async { Ok(()) }
        })
        .on_send(move |_| {
            on_send.sends.fetch_add(1, Ordering::SeqCst);
            async { Ok(()) }
        })
        .on_bip_broadcast_endpoint(move || {
            on_read.bip_reads.fetch_add(1, Ordering::SeqCst);
            Some(if on_read.starts.load(Ordering::SeqCst) == 0 {
                std::net::SocketAddrV4::new([198, 51, 100, 255].into(), 0)
            } else {
                std::net::SocketAddrV4::new([192, 168, 1, 255].into(), 47808)
            })
        })
        .build()
}

fn oid(kind: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(kind, instance).unwrap()
}

fn selected() -> ObjectIdentifier {
    oid(ObjectType::AUDIT_REPORTER, 1)
}
fn target() -> ObjectIdentifier {
    oid(ObjectType::AUDIT_REPORTER, 2)
}

fn database() -> ObjectDatabase {
    let mut db = crate::identity::DeviceIdentity::new(123, 42)
        .unwrap()
        .build_database()
        .unwrap();
    db.get_mut(&oid(ObjectType::DEVICE, 123))
        .unwrap()
        .device_authority_internal()
        .unwrap()
        .provision_audit_recipient(bacnet_types::constructed::BACnetRecipient::Device(oid(
            ObjectType::DEVICE,
            456,
        )))
        .unwrap();
    for instance in [1, 2] {
        let mut reporter =
            AuditReporterObject::new(instance, format!("Reporter-{instance}")).unwrap();
        // Silence must not depend on the default disabled audit level.
        reporter.set_audit_level(AuditLevel::AUDIT_ALL).unwrap();
        reporter
            .set_auditable_operations(
                bacnet_types::bitstring::AuditOperationFlags::from_bits(0xff).unwrap(),
            )
            .unwrap();
        reporter.set_issue_confirmed_notifications(true).unwrap();
        db.add(Box::new(reporter)).unwrap();
    }
    db
}

/// A node's builder over a counted loopback link, with the Device a source
/// Audit Reporter needs and the read-only server, which decides every
/// mutation; the link's peer end; and what the link counts.
fn session() -> (
    NodeBuilder<Prebuilt<TestTransport>>,
    LoopbackTransport,
    Arc<Observations>,
) {
    let (inner, peer) = LoopbackTransport::pair(vec![1], vec![2]);
    let observed = Arc::new(Observations::default());
    let builder = Node::builder(Prebuilt::new(observed_transport(inner, observed.clone())))
        .device(crate::identity::DeviceIdentity::new(123, 42).unwrap())
        .server(read_only_server());
    (builder, peer, observed)
}

/// A built node with this database and selection.
async fn built(
    builder: NodeBuilder<Prebuilt<TestTransport>>,
    db: ObjectDatabase,
    selection: ObjectIdentifier,
) -> Node<TestTransport> {
    builder
        .database(db)
        .source_audit_reporter(selection)
        .build()
        .await
        .unwrap()
}

/// What a corrected configuration does: a node starts once its settings
/// are right, so the next one, built with the stock database and the
/// selected Reporter, starts and stops.
async fn corrected() {
    let (builder, _peer, observed) = session();
    let mut session = built(builder, database(), selected()).await;
    session.start().await.unwrap();
    session.stop().await.unwrap();
    assert_eq!(observed.starts.load(Ordering::SeqCst), 1);
}

fn source(db: &ObjectDatabase, oid: ObjectIdentifier) -> bool {
    match db
        .get(&oid)
        .unwrap()
        .read_property(PropertyIdentifier::AUDIT_SOURCE_REPORTER, None)
        .unwrap()
    {
        PropertyValue::Boolean(source) => source,
        value => panic!("invalid source property: {value:?}"),
    }
}

#[path = "source_reporter_forwarding_tests.rs"]
mod forwarding;

#[path = "source_reporter_averaging_tests.rs"]
mod averaging;

#[path = "source_reporter_command_run_tests.rs"]
mod command_run;

#[path = "source_audit_recipient_tests.rs"]
mod recipient;

/// A source Reporter's node shares its database with its server, and its
/// start sends nothing. (Before #2617 a client-only session ran this
/// without a server too; a node with a Device always runs one now.)
#[tokio::test(start_paused = true)]
async fn the_server_shares_the_source_database_and_startup_is_silent() {
    let (builder, peer, observed) = session();
    let mut session = built(builder, database(), selected()).await;
    assert!(!source(
        &*session.database.as_ref().unwrap().read().await,
        selected()
    ));
    assert_eq!(observed.starts.load(Ordering::SeqCst), 0);
    assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
    session.start().await.unwrap();
    assert!(session.is_running());
    assert!(session.server().is_some());
    let db = session.database.as_ref().unwrap();
    let weak = Arc::downgrade(db);
    {
        let db = db.read().await;
        assert!(source(&db, selected()));
        assert!(db.check_removable(&selected()).is_err());
        assert!(!source(&db, target()));
        assert!(db.check_removable(&target()).is_ok());
    }
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::task::yield_now().await;
    assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
    assert_eq!(session.active_leases(), 0);
    // A session starts once (#1833).
    assert!(matches!(
        session.start().await.map_err(Error::from),
        Err(Error::State(
            bacnet_types::error::Lifecycle::AlreadyStarted,
            _
        ))
    ));
    assert_eq!(observed.starts.load(Ordering::SeqCst), 1);
    // The server sees the same promoted object, not a second database.
    let mut peer = Node::builder(Prebuilt::new(peer))
        .silent_client()
        .build()
        .await
        .unwrap();
    peer.start().await.unwrap();
    let ack = peer
        .client()
        .unwrap()
        .read_property(
            &[1],
            selected(),
            PropertyIdentifier::AUDIT_SOURCE_REPORTER,
            None,
        )
        .await
        .unwrap();
    assert_eq!(ack.property_value.as_slice(), &[0x11]); // BACnet application Boolean TRUE
    peer.stop().await.unwrap();
    session.stop().await.unwrap();
    assert_eq!(observed.stops.load(Ordering::SeqCst), 1);
    assert!(!session.is_running());
    // Stopped, it is closed for good: what needs it running says so.
    assert!(matches!(
        session.stop().await,
        Err(Error::State(bacnet_types::error::Lifecycle::Closed, ref text))
            if text.to_string() == "endpoint session is not running"
    ));
    assert!(!source(
        &*session.database.as_ref().unwrap().read().await,
        selected()
    ));
    drop(session);
    // The server's drop hands its handle to a task, which lets go of it on
    // the runtime's next turn, as a standalone server's drop does (#2617).
    let wait = Duration::from_secs(1);
    crate::session::eventually::eventually(wait, "the database let go", async || {
        weak.upgrade().is_none()
    })
    .await;
}

async fn rejected(session: &mut Node<TestTransport>, observed: &Observations, expected: &str) {
    let before = if let Some(db) = &session.database {
        let db = db.read().await;
        Some(
            db.iter_objects()
                .filter(|(oid, _)| oid.object_type() == ObjectType::AUDIT_REPORTER)
                .map(|(oid, object)| {
                    (
                        oid,
                        object
                            .read_property(PropertyIdentifier::AUDIT_SOURCE_REPORTER, None)
                            .ok(),
                        db.check_removable(&oid).is_ok(),
                        std::ptr::from_ref(object).cast::<()>(),
                    )
                })
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    // The session's refusals of its configuration, and bacnet-objects'
    // identity check ("must match identity"), are each a configuration
    // refusal (#1833).
    for _ in 0..2 {
        let result = session.start().await.map_err(Error::from);
        let refused = match &result {
            Err(Error::InvalidConfig(refusal)) => refusal.to_string(),
            other => panic!("expected {expected}: {other:?}"),
        };
        assert!(refused.contains(expected), "expected {expected}: {refused}");
        assert_eq!(
            session.lifecycle.load(Ordering::Acquire),
            Lifecycle::Ready as u8
        );
        assert!(!session.is_running());
        // Refused before its link started, it can start again.
        assert!(matches!(
            session.client(),
            Err(Error::State(bacnet_types::error::Lifecycle::NotRunning, _))
        ));
        assert!(session.server.is_none());
        assert!(session.dispatch_task.is_none() && session.egress.is_none());
        assert_eq!(observed.starts.load(Ordering::SeqCst), 0);
        assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
        if let Some(before) = &before {
            let db = session.database.as_ref().unwrap().read().await;
            for (oid, value, deleteable, original) in before {
                let object = db.get(oid).unwrap();
                assert_eq!(
                    *original,
                    std::ptr::from_ref(object).cast::<()>(),
                    "validation replaced an object"
                );
                assert_eq!(
                    &object
                        .read_property(PropertyIdentifier::AUDIT_SOURCE_REPORTER, None)
                        .ok(),
                    value
                );
                assert_eq!(db.check_removable(oid).is_ok(), *deleteable);
            }
        }
    }
}

/// A Reporter without a database is refused by the build, before the link
/// is opened; the build given one starts.
#[tokio::test(start_paused = true)]
async fn a_missing_database_is_refused_by_the_build() {
    let (builder, _peer, observed) = session();
    let refused = builder
        .source_audit_reporter(selected())
        .build()
        .await
        .map(drop)
        .unwrap_err();
    assert!(refused.database().is_none());
    let refused = Error::from(refused).to_string();
    assert!(refused.contains("give it with database()"), "{refused}");
    assert_eq!(observed.starts.load(Ordering::SeqCst), 0);
    corrected().await;
}

#[tokio::test(start_paused = true)]
async fn device_validation_is_atomic_and_correctable() {
    for case in ["missing", "lower", "mismatch"] {
        let (builder, _peer, observed) = session();
        let mut db = database();
        if case == "missing" {
            db.remove(&oid(ObjectType::DEVICE, 123)).unwrap();
        }
        // A lower Device is the local Device (#1204), so identity 123 is a
        // mismatch.
        if case == "lower" {
            let mut other = crate::identity::DeviceIdentity::new(50, 42)
                .unwrap()
                .build_database()
                .unwrap();
            let device = other.remove(&oid(ObjectType::DEVICE, 50)).unwrap().unwrap();
            // build_database uses the instance in the default Device name.
            db.add(device).unwrap();
        }
        let identity =
            crate::identity::DeviceIdentity::new(if case == "mismatch" { 456 } else { 123 }, 42)
                .unwrap();
        let mut session = built(builder.device(identity), db, selected()).await;
        rejected(
            &mut session,
            &observed,
            if case == "missing" {
                "concrete local Device"
            } else {
                "must match identity"
            },
        )
        .await;
        corrected().await;
    }
}

// Reporter-shaped downstream object without the opt-in Reporter capability.
struct ForeignReporter {
    oid: ObjectIdentifier,
    source: Option<bool>,
    capability: Option<AuditReporterObject>,
}

impl BACnetObject for ForeignReporter {
    fn audit_reporter(&self) -> Option<&AuditReporterObject> {
        self.capability.as_ref()
    }
    fn object_identifier(&self) -> ObjectIdentifier {
        self.oid
    }
    fn object_name(&self) -> &str {
        self.capability
            .as_ref()
            .map_or("Foreign Reporter", |reporter| reporter.object_name())
    }
    fn read_property(&self, p: PropertyIdentifier, _: Option<u32>) -> Result<PropertyValue, Error> {
        if p == PropertyIdentifier::AUDIT_SOURCE_REPORTER
            && let Some(source) = self.source
        {
            return Ok(PropertyValue::Boolean(source));
        }
        Err(Error::unsupported("unsupported property"))
    }
    fn write_property(
        &mut self,
        _: PropertyIdentifier,
        _: Option<u32>,
        _: PropertyValue,
        _: Option<u8>,
    ) -> Result<(), Error> {
        Err(Error::unsupported("not writable"))
    }
    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        crate::test_rows::read_only(&[])
    }
}

#[tokio::test(start_paused = true)]
async fn selection_validation_is_atomic_and_correctable() {
    for case in [
        "absent",
        "wrong type",
        "non capable",
        "mismatched capability",
    ] {
        let (builder, _peer, observed) = session();
        let mut db = database();
        if matches!(case, "non capable" | "mismatched capability") {
            db.add(Box::new(ForeignReporter {
                oid: selected(),
                source: Some(false),
                capability: (case == "mismatched capability")
                    .then(|| AuditReporterObject::new(3, "Wrong capability identity").unwrap()),
            }))
            .unwrap();
        }
        let selection = match case {
            "absent" => oid(ObjectType::AUDIT_REPORTER, 99),
            "wrong type" => oid(ObjectType::DEVICE, 123),
            _ => selected(),
        };
        let expected = match case {
            "absent" => "absent from the database",
            "wrong type" => "must be an Audit Reporter",
            _ => "lacks the Audit Reporter capability",
        };
        let mut session = built(builder, db, selection).await;
        rejected(&mut session, &observed, expected).await;
        corrected().await;
    }
}

#[tokio::test(start_paused = true)]
async fn conflicting_or_unknown_foreign_source_is_rejected_before_mutation() {
    for state in [Some(true), None] {
        let (builder, _peer, observed) = session();
        let mut db = database();
        db.add(Box::new(ForeignReporter {
            oid: target(),
            source: state,
            capability: None,
        }))
        .unwrap();
        let mut session = built(builder, db, selected()).await;
        rejected(
            &mut session,
            &observed,
            if state.is_some() {
                "conflicting source"
            } else {
                "cannot determine"
            },
        )
        .await;
    }
}

#[tokio::test(start_paused = true)]
async fn existing_source_is_idempotent_but_conflicting_selection_is_not() {
    let existing = || {
        let mut db = database();
        db.add(Box::new(ForeignReporter {
            oid: target(),
            source: Some(true),
            capability: Some(AuditReporterObject::new(2, "Existing source").unwrap()),
        }))
        .unwrap();
        db
    };
    let (builder, _peer, observed) = session();
    let mut session = built(builder, existing(), selected()).await;
    rejected(&mut session, &observed, "conflicting source").await;
    let (builder, _peer, _) = self::session();
    let mut session = built(builder, existing(), target()).await;
    session.start().await.unwrap();
    {
        let db = session.database.as_ref().unwrap().read().await;
        assert!(source(&db, target()));
        assert!(db.check_removable(&target()).is_err());
    }
    session.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn source_database_is_released_on_drop_without_stop() {
    let (builder, _peer, _) = session();
    let mut session = built(builder, database(), selected()).await;
    session.start().await.unwrap();
    let weak = Arc::downgrade(session.database.as_ref().unwrap());
    drop(session);
    // The session's aborted tasks, and its server's, let go of their
    // handles once the runtime drops them.
    crate::session::eventually::eventually(
        Duration::from_secs(2),
        "the dropped session lets go of the database",
        async || weak.upgrade().is_none(),
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn duplicate_sources_assembled_locally_are_rejected_atomically() {
    let (builder, _peer, observed) = session();
    let mut first = database();
    // Downstream objects may already claim source roles; no built-in promotion
    // primitive is needed (or available) to exercise duplicate validation.
    for instance in [1, 2] {
        first
            .add(Box::new(ForeignReporter {
                oid: oid(ObjectType::AUDIT_REPORTER, instance),
                source: Some(true),
                capability: Some(
                    AuditReporterObject::new(instance, format!("Source-{instance}")).unwrap(),
                ),
            }))
            .unwrap();
    }
    let mut session = built(builder, first, selected()).await;
    rejected(&mut session, &observed, "conflicting source").await;
}

#[tokio::test(start_paused = true)]
async fn repeated_pre_start_selection_only_wraps_the_final_choice() {
    let (builder, _peer, _) = session();
    let mut session = builder
        .database(database())
        .source_audit_reporter(selected())
        .source_audit_reporter(target())
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    {
        let db = session.database.as_ref().unwrap().read().await;
        assert!(!source(&db, selected()));
        assert!(db.check_removable(&selected()).is_ok());
        assert!(source(&db, target()));
        assert!(db.check_removable(&target()).is_err());
    }
    session.stop().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn selected_source_requires_typed_recipient_before_start() {
    let (builder, _peer, observed) = session();
    let mut db = database();
    db.remove(&oid(ObjectType::DEVICE, 123)).unwrap();
    db.add(Box::new(
        bacnet_objects::device::DeviceObject::new(bacnet_objects::device::DeviceConfig {
            identity: bacnet_objects::DeviceIdentity::new(123, 0).expect("valid Device identity"),
            ..Default::default()
        })
        .unwrap(),
    ))
    .unwrap();
    db.get_mut(&selected())
        .unwrap()
        .audit_reporter_mut()
        .expect("an Audit Reporter")
        .configure(
            AuditLevel::NONE,
            bacnet_types::bitstring::AuditOperationFlags::empty(),
            false,
            None,
            bacnet_types::bitstring::BACnetPriorityFilter::empty(),
            None,
        )
        .unwrap();
    let mut session = built(builder, db, selected()).await;
    assert!(
        session.start().await.is_err(),
        "source profile must not activate without its Device value"
    );
    assert_eq!(observed.starts.load(Ordering::SeqCst), 0);
    assert!(!source(
        &*session.database.as_ref().unwrap().read().await,
        selected()
    ));
    // NONE still requires provision; the refused start left the node ready
    // to start again, and one built with that value repaired starts.
    assert!(session.can_start());
    corrected().await;
}

#[tokio::test(start_paused = true)]
async fn source_audit_needs_a_server_that_decides_mutations() {
    // The read-only server decides every mutation, so source Audit starts
    // beside it (#2617); a builder whose policy decides none is refused by
    // the build, before the link is opened.
    let (builder, _peer, observed) = session();
    let refused = builder
        .database(database())
        .source_audit_reporter(selected())
        .server(bacnet_server::server::BACnetServer::generic_builder())
        .build()
        .await
        .map(drop)
        .unwrap_err();
    assert!(refused.database().is_some(), "the build hands it back");
    let refused = Error::from(refused).to_string();
    assert!(refused.contains("decides mutations"), "{refused}");
    assert_eq!(observed.starts.load(Ordering::SeqCst), 0);
    corrected().await;
}

#[path = "source_start_cleanup_tests.rs"]
mod start_cleanup;
