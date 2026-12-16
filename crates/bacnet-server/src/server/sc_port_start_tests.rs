//! A server's BACnet/SC ports at its start (#2852, design note §6.6): what
//! storage holds wins over what the link was built with and goes in force
//! before the port is served, a stored set the link refuses refuses the
//! start and never falls back, and the start's save to storage decides
//! whether written changes can be activated.
//!
//! The first tests start a server through its whole start, on a link
//! that lends [`Link`], at the default claim (no certificate Files); what
//! a claim of 24 needs there is `claim`'s. The rest take a running site's ports again as a
//! start takes them (`start_sc_ports_for_test`), at claim 24, where the
//! Files and the rows that take changes are.
use super::*;
use crate::sc_port_change::{ScPortActivation, ScPortApiError, ScPortStage};
use crate::server::test_transport::TestTransport;
use crate::server::warn_spy::WarnSpy;
use bacnet_objects::DeviceIdentity;
use bacnet_objects::device_identity::{NetworkPortEntry, build_database_with_extra};
use bacnet_objects::network_port::ScCertificateFiles;
use bacnet_types::data_link::DataLink;

const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
const UUID: [u8; 16] = [0x52; 16];

/// One PEM block of the certificate label around `body`: framed as a
/// certificate File holds one, which is all a link that is not a TLS
/// library's looks at.
fn pem(body: &str) -> Vec<u8> {
    format!("-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----\n").into_bytes()
}

/// The certificates a link was built with.
fn built_with() -> ScPortCertificatePems {
    ScPortCertificatePems::new(pem("QnVpbHQ"), [pem("SXNzdWVy"), Vec::new()])
}

/// A set an activation stored earlier: another operational certificate,
/// the first issuer moved to the second slot, direct initiate off.
fn stored() -> ScPortSnapshot {
    ScPortSnapshot::new(
        ScPortOrigin::Changed,
        pem("U3RvcmVk"),
        [Vec::new(), pem("SXNzdWVy")],
        ScPortOrigin::Changed,
        false,
        true,
    )
}

/// What a start's probe saves of [`built_with`].
fn configured() -> ScPortSnapshot {
    let built = built_with();
    let origin = ScPortOrigin::Configured;
    ScPortSnapshot::new(origin, built.operational, built.issuers, origin, true, true)
}

/// Port 2's certificate Files: the operational certificate's, then the
/// two issuers'.
fn file(index: usize) -> ObjectIdentifier {
    oid(
        ObjectType::FILE,
        ScCertificateFiles::DEFAULT.instances()[index],
    )
}

/// Start a server whose identity declares port 2, on a BACnet/SC link
/// lending `link`, with `store` and a ReinitializeDevice handler. The
/// link stays open while the returned sender is held.
async fn start_on(
    link: &Arc<Link>,
    store: &Arc<Store>,
) -> (
    Result<BACnetServer<TestTransport>, StartError>,
    tokio::sync::mpsc::Sender<bacnet_transport::port::ReceivedNpdu>,
) {
    let identity = DeviceIdentity::new(2852, 0)
        .unwrap()
        .with_device_uuid(UUID)
        .with_network_port(NetworkPortEntry::sc(2, 20, VMAC))
        .unwrap();
    let db = build_database_with_extra(&identity, Vec::new()).unwrap();
    let (inbound, rx) = tokio::sync::mpsc::channel(4);
    let lent: Arc<dyn ScPortStatus> = link.clone();
    let transport = TestTransport::builder()
        .local_mac(&VMAC)
        .data_link(DataLink::Sc)
        .inbound(rx)
        .sc_port_status(lent)
        .build();
    let config = ServerConfig {
        device: identity,
        sc_port_persistence: Some(store.clone()),
        on_reinitialize: Some(Arc::new(|_, _| Ok(()))),
        ..Default::default()
    };
    (BACnetServer::start(config, db, transport).await, inbound)
}

/// §6.6: what storage holds wins at start. The link is asked to build on
/// the stored set, with each stored setting, and swaps it in before the
/// port is served; the copy in effect is the stored set; the start says
/// which part differs from the link's, with the fingerprints of both sets
/// and the settings of both. Below claim 24 the port
/// takes no change, so nothing is probed and nothing is activated.
#[tokio::test]
async fn a_start_runs_what_storage_holds() {
    let (spy, _guard) = WarnSpy::install();
    let link = Arc::new(Link::default());
    link.built_with.set(built_with()).unwrap();
    let store = Arc::new(Store::default());
    store.put(port(), stored());
    let (started, _inbound) = start_on(&link, &store).await;
    let mut server = started.unwrap();
    assert_eq!(link.restores.load(Ordering::SeqCst), 1);
    assert_eq!(link.activated.load(Ordering::SeqCst), 1, "swapped in");
    assert_eq!(link.reconnected.load(Ordering::SeqCst), 1);
    let asked = link.asked.lock().unwrap().clone().unwrap();
    assert_eq!(asked.direct_initiate, Some(false));
    assert_eq!(asked.direct_accept, Some(true));
    let certificates = asked.certificates.unwrap();
    assert_eq!(certificates.operational, stored().operational_certificate);
    assert_eq!(certificates.issuers, stored().issuer_certificates);
    let db = server.db.read().await;
    // Direct initiate is off as stored; below claim 24 no row shows it.
    assert_eq!(db.sc_port_snapshot_internal(&port()), Some(stored()));
    drop(db);
    assert_eq!(store.saves(), 0, "nothing to probe below claim 24");
    assert_eq!(
        server.sc_port_activation(),
        ScPortActivation::NoPortTakesChanges
    );
    let warned = spy.warnings();
    let differing = |part: &str| {
        let said = format!("the {part} an activation stored differ from those the link was built");
        (warned.iter())
            .find(|warning| warning.message.contains(&said))
            .unwrap_or_else(|| panic!("{warned:?}"))
    };
    let field = |warning: &crate::server::warn_spy::Warning, name: &str| {
        let prefix = format!("{name}=");
        (warning.fields.iter())
            .find_map(|field| field.strip_prefix(&prefix).map(str::to_owned))
            .unwrap()
    };
    let certificates = differing("certificates");
    assert_ne!(
        field(certificates, "stored"),
        field(certificates, "configured")
    );
    assert!(
        !field(certificates, "configured").contains("none"),
        "{certificates:?}"
    );
    let settings = differing("direct-connect settings");
    assert_eq!(field(settings, "stored"), "initiate off, accept on");
    assert_eq!(field(settings, "configured"), "initiate on, accept on");
    server.stop().await.unwrap();
}

/// The start names the parts that win and differ from what the link was
/// built with, and no other: each of the two, both, or neither. A part the
/// configuration gave is never one, however it differs.
#[tokio::test]
async fn a_start_names_only_the_parts_that_win_and_differ() {
    let parts = ["certificates", "direct-connect settings"];
    let named = |warned: &[crate::server::warn_spy::Warning]| {
        parts.map(|part| {
            let said = format!("the {part} an activation stored differ");
            (warned.iter()).any(|warning| warning.message.contains(&said))
        })
    };
    let (configured_by, changed_by) = (ScPortOrigin::Configured, ScPortOrigin::Changed);
    let mut off = configured();
    off.direct_initiate = false;
    let mut certificates = stored();
    certificates.direct_initiate = true;
    for (record, marks, names) in [
        (configured(), (changed_by, changed_by), [false, false]),
        (off.clone(), (changed_by, changed_by), [false, true]),
        (off, (changed_by, configured_by), [false, false]),
        (
            certificates.clone(),
            (changed_by, changed_by),
            [true, false],
        ),
        (certificates, (configured_by, changed_by), [false, false]),
        (stored(), (changed_by, changed_by), [true, true]),
        (stored(), (changed_by, configured_by), [true, false]),
        (stored(), (configured_by, changed_by), [false, true]),
        (stored(), (configured_by, configured_by), [false, false]),
    ] {
        let mut record = record;
        (record.certificates_origin, record.settings_origin) = marks;
        let (spy, _guard) = WarnSpy::install();
        let mut site = site_at_start(Some(built_with()), Some(record.clone())).await;
        site.f.server.start_sc_ports_for_test().await.unwrap();
        let warned = spy.warnings();
        assert_eq!(named(&warned), names, "{record:?}: {warned:?}");
        site.stop().await;
    }
}

/// §6.6: a stored set the link refuses refuses the start, naming the
/// port and the reason; nothing is swapped in and nothing falls back to
/// what the link was built with. The database comes back, as from any
/// refused start.
#[tokio::test]
async fn a_stored_set_the_link_refuses_refuses_the_start() {
    let link = Arc::new(Link::default());
    link.built_with.set(built_with()).unwrap();
    let error = (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_INVALID);
    *link.refuse_restore.lock().unwrap() = Some(ScPortRefusal::new(error, "no issuer verifies it"));
    let store = Arc::new(Store::default());
    store.put(port(), stored());
    let (started, _inbound) = start_on(&link, &store).await;
    let (error, db) = started.err().unwrap().into_parts();
    let said = error.to_string();
    assert!(said.contains("BACnet/SC port 2"), "{said}");
    assert!(said.contains("CERTIFICATE_INVALID"), "{said}");
    assert!(said.contains("no issuer verifies it"), "{said}");
    assert!(said.contains("do not stand in"), "{said}");
    assert!(db.is_some());
    assert_eq!(link.restores.load(Ordering::SeqCst), 1);
    assert_eq!(link.activated.load(Ordering::SeqCst), 0, "nothing swapped");
    assert_eq!(store.saves(), 0);
}

/// §6.6: storage that can't be read refuses the start, and so does a
/// stored enable on for a function the link was not built for, before
/// the link is asked.
#[tokio::test]
async fn unreadable_storage_and_an_unbuilt_function_refuse_the_start() {
    let link = Arc::new(Link::default());
    let store = Arc::new(Store::default());
    store.fail_loads("the disk is gone");
    let (started, _inbound) = start_on(&link, &store).await;
    let said = started.err().unwrap().error().to_string();
    assert!(said.contains("BACnet/SC port 2"), "{said}");
    assert!(said.contains("the disk is gone"), "{said}");

    // Both enables stored on: a link built for both takes them, and one
    // built for neither is never asked.
    let link = Arc::new(Link::default());
    let store = Arc::new(Store::default());
    let mut on = stored();
    on.direct_initiate = true;
    store.put(port(), on.clone());
    let (started, _inbound) = start_on(&link, &store).await;
    let mut server = started.unwrap();
    assert_eq!(link.restores.load(Ordering::SeqCst), 1);
    server.stop().await.unwrap();
    let narrow = Arc::new(Narrow(Link::default()));
    let store = Arc::new(Store::default());
    store.put(port(), on);
    let (started, _inbound) = start_on_lent(narrow.clone(), &store).await;
    let said = started.err().unwrap().error().to_string();
    assert!(said.contains("SC_DIRECT_CONNECT_INITIATE_ENABLE"), "{said}");
    assert_eq!(narrow.0.restores.load(Ordering::SeqCst), 0, "not asked");
}

/// A link built with no direct connections of either kind.
struct Narrow(Link);

impl ScPortStatus for Narrow {
    fn hub_connector_state(&self) -> bacnet_types::enums::ScHubConnectorState {
        self.0.hub_connector_state()
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        None
    }
    fn settings(&self) -> Option<ScPortSettings> {
        Some(ScPortSettings::default())
    }
    fn restore(&self, stored: &ScPortChanges) -> Result<ScPortRestore, ScPortRefusal> {
        self.0.restore(stored)
    }
}

/// [`start_on`], lending `lent`.
async fn start_on_lent(
    lent: Arc<dyn ScPortStatus>,
    store: &Arc<Store>,
) -> (
    Result<BACnetServer<TestTransport>, StartError>,
    tokio::sync::mpsc::Sender<bacnet_transport::port::ReceivedNpdu>,
) {
    let identity = DeviceIdentity::new(2852, 0)
        .unwrap()
        .with_device_uuid(UUID)
        .with_network_port(NetworkPortEntry::sc(2, 20, VMAC))
        .unwrap();
    let db = build_database_with_extra(&identity, Vec::new()).unwrap();
    let (inbound, rx) = tokio::sync::mpsc::channel(4);
    let transport = TestTransport::builder()
        .local_mac(&VMAC)
        .data_link(DataLink::Sc)
        .inbound(rx)
        .sc_port_status(lent)
        .build();
    let config = ServerConfig {
        device: identity,
        sc_port_persistence: Some(store.clone()),
        ..Default::default()
    };
    (BACnetServer::start(config, db, transport).await, inbound)
}

/// A link that takes no changes can't run a stored set: the start is
/// refused, whatever the link was built with.
#[tokio::test]
async fn a_link_that_takes_no_changes_refuses_a_stored_set() {
    struct Fixed;
    impl ScPortStatus for Fixed {
        fn hub_connector_state(&self) -> bacnet_types::enums::ScHubConnectorState {
            bacnet_types::enums::ScHubConnectorState::CONNECTED_TO_PRIMARY
        }
        fn vmac(&self) -> Option<[u8; 6]> {
            None
        }
        fn settings(&self) -> Option<ScPortSettings> {
            None
        }
    }
    let store = Arc::new(Store::default());
    let mut off = stored();
    off.direct_accept = false;
    store.put(port(), off);
    let (started, _inbound) = start_on_lent(Arc::new(Fixed), &store).await;
    let said = started.err().unwrap().error().to_string();
    assert!(said.contains("the link takes no changes"), "{said}");
}

/// A site at claim 24 whose link names `built_with` and whose storage
/// holds `stored`, its ports not yet taken.
async fn site_at_start(
    built_with: Option<ScPortCertificatePems>,
    stored: Option<ScPortSnapshot>,
) -> Site {
    let built = Built {
        pems: bacnet_objects::database::ScCertificatePems {
            operational: Some(pem("UHVibGlzaGVk")),
            issuers: [None, None],
            signing_request: None,
        },
        start: Some((built_with, stored)),
        ..Built::default()
    };
    site_built(Some(policy(|_| true)), built).await
}

impl Site {
    /// What the File at `index` holds.
    async fn file_holds(&self, index: usize) -> Vec<u8> {
        let db = self.f.server.db.read().await;
        let file = db.get(&file(index)).unwrap();
        let read = file
            .file_storage()
            .unwrap()
            .read_stream(0, 1 << 16)
            .unwrap();
        read.data
    }
}

/// §6.6 at claim 24: the stored set goes in force before the port is
/// served, the certificate Files holding it, nothing pending; the probe
/// saves it again, so changes can be activated, and a write is taken.
#[tokio::test]
async fn the_files_and_the_copy_in_effect_hold_the_stored_set() {
    let mut site = site_at_start(Some(built_with()), Some(stored())).await;
    site.f.server.start_sc_ports_for_test().await.unwrap();
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    assert_eq!(site.file_holds(0).await, stored().operational_certificate);
    assert_eq!(site.file_holds(1).await, Vec::<u8>::new());
    assert_eq!(site.file_holds(2).await, stored().issuer_certificates[1]);
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(false));
    assert_eq!(site.read(INITIATE).await, off());
    assert_eq!(site.store.stored(port()), Some(stored()));
    assert_eq!(site.store.saves(), 1, "the probe");
    assert_eq!(
        site.f.server.sc_port_activation(),
        ScPortActivation::Activates
    );
    // The port takes changes: a write waits.
    let on = PropertyValue::Boolean(true);
    assert_eq!(site.write(INITIATE, on).await, None);
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(true));
    // Loaded, restored and saved with no guard held.
    assert!(site.link.guards.seen("load").iter().all(|free| *free));
    assert!(site.link.guards.seen("restore").iter().all(|free| *free));
    assert!(site.link.guards.seen("save").iter().all(|free| *free));
    site.stop().await;
}

/// With nothing stored, what the link was built with goes in the Files
/// and the copy in effect, and the probe gives it to storage, marked as
/// the configuration's.
#[tokio::test]
async fn with_nothing_stored_the_probe_keeps_what_the_link_was_built_with() {
    let mut site = site_at_start(Some(built_with()), None).await;
    site.f.server.start_sc_ports_for_test().await.unwrap();
    let configured = configured();
    assert_eq!(site.store.stored(port()), Some(configured.clone()));
    assert_eq!(site.link.restores.load(Ordering::SeqCst), 0);
    assert_eq!(
        site.link.activated.load(Ordering::SeqCst),
        0,
        "it runs them"
    );
    assert_eq!(site.file_holds(0).await, built_with().operational);
    let db = site.f.server.db.read().await;
    assert_eq!(db.sc_port_snapshot_internal(&port()), Some(configured));
    drop(db);
    assert!(site.f.server.sc_port_activation().activates());
    let pics = (site.f.server)
        .generate_pics(&crate::pics::PicsConfig::default())
        .await
        .unwrap();
    assert!(
        pics.sc_ports[0]
            .writable_rows
            .contains(&PropertyIdentifier::COMMAND)
    );
    site.stop().await;
}

/// The probe's refusal turns activation off, says why, and leaves the
/// rows read-only. The start itself is not refused: the server was given
/// what the claim needs, and reports that its storage takes no save.
#[tokio::test]
async fn a_probe_that_fails_leaves_the_port_read_only() {
    let (spy, _guard) = WarnSpy::install();
    let mut site = site_at_start(Some(built_with()), None).await;
    site.store.fail(&[1]);
    site.f.server.start_sc_ports_for_test().await.unwrap();
    let ScPortActivation::StorageRefused { port: at, error } = site.f.server.sc_port_activation()
    else {
        panic!("{:?}", site.f.server.sc_port_activation());
    };
    assert_eq!(at, port());
    assert!(error.contains("the disk is full"), "{error}");
    let denied = (ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED);
    assert_eq!(site.write(INITIATE, off()).await, Some(denied));
    // The application's port API is refused for the same reason (#2886).
    let refused = site.api().stage(ScPortStage::DirectInitiate(false)).await;
    let Err(ScPortApiError::ActivationOff(ScPortActivation::StorageRefused { .. })) = refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(site.store.saves(), 1, "the probe's alone");
    // Its PICS says so, and lists nothing a peer could change.
    let pics = (site.f.server)
        .generate_pics(&crate::pics::PicsConfig::default())
        .await
        .unwrap();
    let [declared] = pics.sc_ports.as_slice() else {
        panic!("one port: {:?}", pics.sc_ports);
    };
    assert_eq!(
        declared.activation,
        Some(site.f.server.sc_port_activation())
    );
    assert!(declared.writable_rows.is_empty());
    assert!(!pics.generate_text().contains("VALIDATE_CHANGES"));
    // What the link was built with is in force all the same.
    assert_eq!(site.file_holds(0).await, built_with().operational);
    let warned = spy.warnings();
    assert!(
        (warned.iter()).any(|warning| warning
            .message
            .contains("can't be activated on this storage")
            && warning.error.contains("the disk is full")),
        "{warned:?}"
    );
    site.stop().await;
}

/// A stored certificate whose only fault is its date runs all the same:
/// the start logs it, and Command_Validation_Result shows it until the
/// next validation.
#[tokio::test]
async fn an_expired_stored_certificate_runs_and_is_shown() {
    let (spy, _guard) = WarnSpy::install();
    let mut site = site_at_start(Some(built_with()), Some(stored())).await;
    let expired = ScPortRefusal::new(
        (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_EXPIRED),
        "expired",
    )
    .with_property(PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE);
    *site.link.expired.lock().unwrap() = Some(expired);
    site.f.server.start_sc_ports_for_test().await.unwrap();
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    let read = site
        .read(PropertyIdentifier::COMMAND_VALIDATION_RESULT)
        .await;
    let PropertyValue::ApplicationData(octets) = read else {
        panic!("a BACnetHealth");
    };
    let health = bacnet_encoding::constructed::sc_port::decode_health(&octets, 0)
        .unwrap()
        .0;
    assert_eq!(
        health.result,
        (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_EXPIRED)
    );
    assert_eq!(
        health.property,
        Some(PropertyIdentifier::OPERATIONAL_CERTIFICATE_FILE)
    );
    let warned = spy.warnings();
    assert!(
        (warned.iter()).any(|warning| warning.message.contains("outside its validity period")),
        "{warned:?}"
    );
    site.stop().await;
}

/// The start's token is the server's own: with the ports held by an
/// earlier lease, a stored set can't be put in force and the start is
/// refused, the link untouched; with nothing stored, what the link runs
/// stays, nothing is refused, and the server says it activates nothing.
/// A port that shares its link with
/// another can't run a stored set either.
#[tokio::test]
async fn a_stored_set_needs_the_ports_and_a_link_of_their_own() {
    let mut site = site_at_start(Some(built_with()), Some(stored())).await;
    site.f.server.own_sc_ports_for_test().await;
    let said = site.f.server.start_sc_ports_for_test().await.unwrap_err();
    assert!(
        said.to_string().contains("another server holds the port"),
        "{said}"
    );
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    site.stop().await;

    // Nothing stored: the start goes on, but holding no port it reports
    // that it activates nothing, though its probe saved, and says why.
    let (spy, _guard) = WarnSpy::install();
    let mut site = site_at_start(Some(built_with()), None).await;
    site.f.server.own_sc_ports_for_test().await;
    site.f.server.start_sc_ports_for_test().await.unwrap();
    assert_eq!(site.store.saves(), 1);
    assert_eq!(
        site.f.server.sc_port_activation(),
        ScPortActivation::NoPortTakesChanges
    );
    let warned = spy.warnings();
    let held = |warning: &crate::server::warn_spy::Warning| {
        warning
            .message
            .contains("another server holds this database's ports")
    };
    assert!(warned.iter().any(held), "{warned:?}");
    site.stop().await;

    let built = Built {
        second: true,
        start: Some((Some(built_with()), Some(stored()))),
        ..Built::default()
    };
    let mut site = site_built(Some(policy(|_| true)), built).await;
    let said = site.f.server.start_sc_ports_for_test().await.unwrap_err();
    assert!(said.to_string().contains("shares its link"), "{said}");
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    site.stop().await;
}

/// Stop waits for the saves it counts and, with none counted, returns at
/// once without arming a timer: on a runtime with no timer it would
/// panic otherwise.
#[test]
fn stop_with_no_save_counted_arms_no_timer() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let saves = super::super::sc_port_activation::Saves::default();
    runtime.block_on(saves.wait_at_stop());
}

/// A port that lends its hub takes only the direct-connect settings from
/// storage (decision, lead, 2026-12-14): the link is asked to build on
/// the certificates it was built with, those stay in the Files and the
/// copy in effect, and the start says at info that it keeps the stored
/// ones, which differ. Storage holds those again after the start's save,
/// still as a change's. With the stored certificates alike the start says
/// nothing.
#[tokio::test]
async fn a_port_that_lends_its_hub_takes_only_the_stored_settings() {
    let lent = |stored, built_with| Built {
        hub: true,
        pems: bacnet_objects::database::ScCertificatePems {
            operational: Some(pem("UHVibGlzaGVk")),
            issuers: [None, None],
            signing_request: None,
        },
        start: Some((Some(built_with), Some(stored))),
        ..Built::default()
    };
    let keeps = |spy: &WarnSpy| {
        (spy.warnings().into_iter()).find(|said| said.message.contains("lends its hub"))
    };
    let (spy, _guard) = WarnSpy::install_at(tracing::Level::INFO);
    let built = built_with();
    let mut site = site_built(Some(policy(|_| true)), lent(stored(), built.clone())).await;
    site.f.server.start_sc_ports_for_test().await.unwrap();
    let asked = site.link.asked.lock().unwrap().clone().unwrap();
    assert_eq!(asked.certificates.as_ref(), Some(&built));
    assert_eq!(asked.direct_initiate, Some(false), "the stored setting");
    let db = site.f.server.db.read().await;
    assert_eq!(db.sc_port_certificates_internal(&port()), Some(&built));
    assert_eq!(db.sc_port_snapshot_internal(&port()), Some(stored()));
    drop(db);
    assert_eq!(site.store.saves(), 1);
    assert_eq!(site.store.stored(port()), Some(stored()));
    assert_eq!(site.file_holds(0).await, built.operational);
    let said = keeps(&spy).unwrap_or_else(|| panic!("{:?}", spy.warnings()));
    assert!(
        said.fields.iter().any(|field| field.starts_with("stored=")),
        "{said:?}"
    );
    site.stop().await;

    let mut same = stored();
    same.operational_certificate = built.operational.clone();
    same.issuer_certificates = built.issuers.clone();
    let (spy, _guard) = WarnSpy::install_at(tracing::Level::INFO);
    let mut site = site_built(Some(policy(|_| true)), lent(same, built)).await;
    site.f.server.start_sc_ports_for_test().await.unwrap();
    assert!(keeps(&spy).is_none(), "{:?}", spy.warnings());
    site.stop().await;
}

#[path = "sc_port_claim_tests.rs"]
mod claim;
#[path = "sc_port_origin_tests.rs"]
mod origin;
