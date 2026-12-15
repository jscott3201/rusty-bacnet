//! Changes to a BACnet/SC port as a peer sees them (#2852, design note
//! §6.3 to §6.5, §6.9 to §6.11), through the server's request path: every
//! kind is refused until `authorize_sc_port_change` allows it, a granted
//! write waits, an object writing for a peer changes nothing, and a
//! ReinitializeDevice activates what waits only with an `Activate`
//! decision for the change generation that is current under its guard.
//!
//! Port 2 is a BACnet/SC port at claim 24 over a link that takes changes
//! and counts what it is asked to put into effect. CMD-1's action writes
//! the port's SC_Direct_Connect_Initiate_Enable.
use super::*;
use crate::policy::FnPolicy;
use crate::sc_port_change::{ScPortChangeContext, ScPortChangeKind as Kind, ScPortKindCounters};
use bacnet_objects::command::CommandObject;
use bacnet_objects::network_port::{NetworkPortObject, ScPortSnapshot};
use bacnet_services::device_mgmt::ReinitializeDeviceRequest;
use bacnet_types::constructed::{BACnetActionCommand, BACnetActionList};
use bacnet_types::enums::{NetworkPortCommand as Command, ReinitializedState as State};
use bacnet_types::protocol_revision::ProtocolRevision;
use bacnet_types::sc_port::{
    ScPortCertificatePems, ScPortChanges, ScPortReconnect, ScPortRefusal, ScPortRestore,
    ScPortSettings, ScPortStatus, ScPortSwap,
};
use std::sync::atomic::{AtomicBool, AtomicUsize};

#[path = "sc_port_test_store.rs"]
mod store;
use store::{Guards, Store};

const INITIATE: PropertyIdentifier = PropertyIdentifier::SC_DIRECT_CONNECT_INITIATE_ENABLE;
const ACCEPT: PropertyIdentifier = PropertyIdentifier::SC_DIRECT_CONNECT_ACCEPT_ENABLE;
const PENDING: PropertyIdentifier = PropertyIdentifier::CHANGES_PENDING;
const DENIED: (ErrorClass, ErrorCode) = (ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED);
const PASSWORD: &str = "open sesame";

/// A link that takes changes and counts the activations it makes.
#[derive(Default)]
struct Link {
    refuse: AtomicBool,
    /// Set, the link refuses a prepared swap, as one started again since.
    refuse_swap: Arc<AtomicBool>,
    activated: Arc<AtomicUsize>,
    /// How often a link swapped has reconnected.
    reconnected: Arc<AtomicUsize>,
    /// Set, the link takes no changes.
    fixed: AtomicBool,
    /// Set, its check panics.
    panics: AtomicBool,
    /// What it was last asked to check or to prepare.
    asked: std::sync::Mutex<Option<ScPortChanges>>,
    /// Whether each check, preparation and swap found the database free.
    guards: Guards,
    /// Set, the link checks the certificates that wait as a real link
    /// does: with its TLS library, over the configuration it runs on.
    #[cfg(feature = "sc-tls")]
    tls: std::sync::OnceLock<bacnet_transport::sc_tls::ScNodeTlsConfig>,
    /// The certificates it says it was built with; none until set.
    built_with: std::sync::OnceLock<ScPortCertificatePems>,
    /// How often a start had it build on a stored set.
    restores: AtomicUsize,
    /// Set, a start's restore is refused with this.
    refuse_restore: std::sync::Mutex<Option<ScPortRefusal>>,
    /// Set, a start's restore reports this as its date's refusal.
    expired: std::sync::Mutex<Option<ScPortRefusal>>,
}

impl ScPortStatus for Link {
    fn hub_connector_state(&self) -> bacnet_types::enums::ScHubConnectorState {
        bacnet_types::enums::ScHubConnectorState::CONNECTED_TO_PRIMARY
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        None
    }
    fn settings(&self) -> Option<ScPortSettings> {
        let mut settings = ScPortSettings::default();
        settings.direct_initiate = true;
        settings.direct_accept_uris = Some(vec!["wss://node.example:4443".into()]);
        Some(settings)
    }
    fn can_change(&self) -> bool {
        !self.fixed.load(Ordering::SeqCst)
    }
    fn check(&self, changes: &ScPortChanges) -> Result<(), ScPortRefusal> {
        assert!(
            !self.panics.load(Ordering::SeqCst),
            "the link's check panics"
        );
        self.guards.note("check");
        *self.asked.lock().unwrap() = Some(changes.clone());
        #[cfg(feature = "sc-tls")]
        if let Some(tls) = self.tls.get() {
            return tls.check_port_changes(changes, true);
        }
        match self.refuse.load(Ordering::SeqCst) {
            true => Err(ScPortRefusal::not_changeable()),
            false => Ok(()),
        }
    }
    fn prepare(&self, changes: &ScPortChanges) -> Result<Box<dyn ScPortSwap>, ScPortRefusal> {
        self.guards.note("prepare");
        *self.asked.lock().unwrap() = Some(changes.clone());
        // A real link builds what it would run on through its TLS library.
        #[cfg(feature = "sc-tls")]
        if let Some(tls) = self.tls.get() {
            tls.prepare_port_changes(changes, true)?;
        }
        if self.refuse.load(Ordering::SeqCst) {
            return Err(ScPortRefusal::not_changeable());
        }
        Ok(self.swap())
    }
    fn certificates(&self) -> Option<ScPortCertificatePems> {
        self.built_with.get().cloned()
    }
    fn restore(&self, stored: &ScPortChanges) -> Result<ScPortRestore, ScPortRefusal> {
        self.guards.note("restore");
        self.restores.fetch_add(1, Ordering::SeqCst);
        *self.asked.lock().unwrap() = Some(stored.clone());
        // A real link builds through its TLS library's start verdict.
        #[cfg(feature = "sc-tls")]
        let dated = match self.tls.get() {
            Some(tls) => tls.restore_port_certificates(stored, true)?.1,
            None => None,
        };
        #[cfg(not(feature = "sc-tls"))]
        let dated = None;
        if let Some(refusal) = self.refuse_restore.lock().unwrap().clone() {
            return Err(refusal);
        }
        let dated = dated.or_else(|| self.expired.lock().unwrap().clone());
        Ok(ScPortRestore::new(self.swap(), dated))
    }
}

impl Link {
    /// What it would swap in.
    fn swap(&self) -> Box<dyn ScPortSwap> {
        Box::new(Swap {
            refuse: Arc::clone(&self.refuse_swap),
            activated: Arc::clone(&self.activated),
            reconnected: Arc::clone(&self.reconnected),
            guards: self.guards.clone(),
        })
    }
}

/// What [`Link`] prepared.
struct Swap {
    refuse: Arc<AtomicBool>,
    activated: Arc<AtomicUsize>,
    reconnected: Arc<AtomicUsize>,
    guards: Guards,
}

impl ScPortSwap for Swap {
    fn swap(self: Box<Self>) -> Result<ScPortReconnect, ScPortRefusal> {
        self.guards.note("swap");
        if self.refuse.load(Ordering::SeqCst) {
            return Err(ScPortRefusal::not_changeable());
        }
        self.activated.fetch_add(1, Ordering::SeqCst);
        let reconnected = self.reconnected;
        Ok(ScPortReconnect::new(move || {
            reconnected.fetch_add(1, Ordering::SeqCst);
        }))
    }
}

fn port() -> ObjectIdentifier {
    oid(ObjectType::NETWORK_PORT, 2)
}

struct Site {
    f: Fixture,
    link: Arc<Link>,
    /// How often the application's ReinitializeDevice handler ran.
    restarts: Arc<AtomicUsize>,
    /// The ports' storage.
    store: Arc<Store>,
}

/// A served device with the port, CMD-1, a Reporter that audits writes and
/// GENERAL operations, a ReinitializeDevice handler and password, and
/// `policy`.
async fn site(policy: Option<FnPolicy>) -> Site {
    site_with(policy, false).await
}

/// [`site`], with a second BACnet/SC port, 3, on the same link when
/// `second` is set: neither port then takes a change.
async fn site_with(policy: Option<FnPolicy>, second: bool) -> Site {
    let built = Built {
        second,
        ..Built::default()
    };
    site_built(policy, built).await
}

/// A hub lent to a port's declaration.
struct Hub;

impl bacnet_types::sc_port::ScHubFunctionStatus for Hub {
    fn enabled(&self) -> bool {
        true
    }
    fn connections(&self) -> Vec<bacnet_types::constructed::BACnetSCHubFunctionConnection> {
        Vec::new()
    }
    fn failed_requests(&self) -> Vec<bacnet_types::constructed::BACnetSCFailedConnectionRequest> {
        Vec::new()
    }
}

/// What a test's site is built with beyond [`site`]'s.
#[derive(Default)]
struct Built {
    /// A second BACnet/SC port, 3, on the same link, which leaves both
    /// read-only.
    second: bool,
    /// Port 2's declaration lends a hub.
    hub: bool,
    /// What the certificate Files hold when published.
    pems: bacnet_objects::database::ScCertificatePems,
    /// Set, the ports are left for the test to take as a start takes
    /// them (`Site::start`), and this is what the link names as the
    /// certificates it was built with, and what storage holds beforehand.
    start: Option<(Option<ScPortCertificatePems>, Option<ScPortSnapshot>)>,
}

async fn site_built(policy: Option<FnPolicy>, built: Built) -> Site {
    let Built {
        second,
        hub,
        pems,
        start,
    } = built;
    let mut reporter = reporter();
    let mut operations = AuditOperationFlags::empty();
    operations.insert(AuditOperation::WRITE);
    operations.insert(AuditOperation::GENERAL);
    reporter.set_auditable_operations(operations).unwrap();
    let mut profile = bacnet_objects::network_port::ScPortProfile::default();
    if hub {
        let lent = bacnet_objects::network_port::ScHubFunction::new(Arc::new(Hub));
        profile = profile.with_hub_function(lent);
    }
    let sc = NetworkPortObject::new_sc_with_profile(2, "sc", 7, [2; 6], 1476, profile).unwrap();
    let mut command = CommandObject::new(1, "CMD-1").unwrap();
    let action = BACnetActionCommand {
        device_identifier: None,
        object_identifier: port(),
        property_identifier: INITIATE,
        property_array_index: None,
        property_value: PropertyValue::Boolean(false),
        priority: None,
        post_delay: None,
        quit_on_failure: false,
        write_successful: true,
    };
    let lists = vec![BACnetActionList {
        commands: vec![action],
    }];
    command.set_action(lists).unwrap();
    let logger = oid(ObjectType::DEVICE, 20);
    let mut f = try_servers_with(
        vec![reporter],
        &[10],
        Some(BACnetRecipient::Device(logger)),
        vec![DeviceBinding::local(logger, LOGGER).unwrap()],
        (true, 1476, AuditCapture::default()),
        vec![Box::new(command)],
    )
    .await
    .unwrap();
    let link = Arc::new(Link::default());
    {
        // The port joins once the server runs: the fixture's device has
        // no Device_UUID, which a start with a BACnet/SC port asks for.
        let mut db = f.server.db.write().await;
        db.add(Box::new(sc)).unwrap();
        if second {
            // Each port names Files of its own.
            let files = bacnet_objects::network_port::ScCertificateFiles {
                operational: 3000,
                issuers: [3001, 3002],
                signing_request: 3003,
            };
            let profile = bacnet_objects::network_port::ScPortProfile::default()
                .with_certificate_files(files);
            let third = NetworkPortObject::new_sc_with_profile(3, "sc-3", 8, [3; 6], 1476, profile);
            db.add(Box::new(third.unwrap())).unwrap();
        }
        db.claim_past_sc_refusal_for_tests(ProtocolRevision::R24);
        let view: Arc<dyn ScPortStatus> = link.clone();
        db.publish_sc_ports_internal(Some(view), &pems, [0; 16])
            .unwrap();
    }
    link.guards.watch(&f.server.db);
    let store = Arc::new(Store::noting(link.guards.clone()));
    let restarts = Arc::new(AtomicUsize::new(0));
    let ran = Arc::clone(&restarts);
    let config = f.server.config_mut();
    config.policy = policy.map(|policy| Arc::new(policy) as Arc<dyn crate::ServerPolicy>);
    config.reinit_password = Some(PASSWORD.into());
    config.on_reinitialize = Some(Arc::new(move |_, _| {
        ran.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    config.sc_port_persistence = Some(store.clone());
    match start {
        None => f.server.own_sc_ports_for_test().await,
        Some((built_with, stored)) => {
            if let Some(built_with) = built_with {
                link.built_with.set(built_with).unwrap();
            }
            if let Some(stored) = stored {
                store.put(port(), stored);
            }
        }
    }
    Site {
        f,
        link,
        restarts,
        store,
    }
}

/// A policy that allows every mutation, and the SC port changes `allow`
/// picks.
fn policy(allow: impl Fn(&ScPortChangeContext) -> bool + Send + Sync + 'static) -> FnPolicy {
    FnPolicy::new().mutation(|_| true).sc_port_change(allow)
}

fn encoded(value: &PropertyValue) -> Vec<u8> {
    let mut bytes = BytesMut::new();
    encode_property_value(&mut bytes, value).unwrap();
    bytes.to_vec()
}

fn code(reply: &Apdu) -> Option<(ErrorClass, ErrorCode)> {
    match reply {
        Apdu::SimpleAck(_) => None,
        Apdu::Error(error) => Some((error.error_class, error.error_code)),
        other => panic!("an answer, not {other:?}"),
    }
}

impl Site {
    /// A peer's WriteProperty to the port: `None` for a SimpleACK.
    async fn write(
        &self,
        property: PropertyIdentifier,
        value: PropertyValue,
    ) -> Option<(ErrorClass, ErrorCode)> {
        self.write_to(port(), property, value).await
    }

    /// A peer's WriteProperty to `object`.
    async fn write_to(
        &self,
        object: ObjectIdentifier,
        property: PropertyIdentifier,
        value: PropertyValue,
    ) -> Option<(ErrorClass, ErrorCode)> {
        let request = wp(object, property, encoded(&value), None);
        code(
            &dispatch(
                &self.f.server,
                ConfirmedServiceChoice::WRITE_PROPERTY,
                request,
            )
            .await,
        )
    }

    async fn command(&self, value: Command) -> Option<(ErrorClass, ErrorCode)> {
        let value = PropertyValue::Enumerated(value.to_raw());
        self.write(PropertyIdentifier::COMMAND, value).await
    }

    /// A peer's ReinitializeDevice with the right password.
    async fn reinitialize(&self, state: State) -> Option<(ErrorClass, ErrorCode)> {
        let mut data = BytesMut::new();
        ReinitializeDeviceRequest {
            reinitialized_state: state,
            password: Some(PASSWORD.into()),
        }
        .encode(&mut data)
        .unwrap();
        let service = ConfirmedServiceChoice::REINITIALIZE_DEVICE;
        code(&dispatch(&self.f.server, service, data.freeze()).await)
    }

    async fn read(&self, property: PropertyIdentifier) -> PropertyValue {
        let db = self.f.server.db.read().await;
        db.get(&port())
            .unwrap()
            .read_property(property, None)
            .unwrap()
    }

    /// Nothing waits, nothing was put into effect, and the row in effect
    /// reads as it did.
    async fn assert_untouched(&self) {
        assert_eq!(self.read(PENDING).await, PropertyValue::Boolean(false));
        assert_eq!(self.read(INITIATE).await, PropertyValue::Boolean(true));
        assert_eq!(self.read(ACCEPT).await, PropertyValue::Boolean(true));
        assert_eq!(self.link.activated.load(Ordering::SeqCst), 0);
    }

    async fn stop(mut self) {
        self.f.server.stop().await.unwrap();
    }

    /// The Audit records sent so far.
    async fn records(&self) -> Vec<BACnetAuditNotification> {
        settle().await;
        notifications(&self.f.transport.sent)
            .into_iter()
            .flat_map(|sent| sent.notifications)
            .collect()
    }
}

fn off() -> PropertyValue {
    PropertyValue::Boolean(false)
}

/// The three writes every test of the default makes.
async fn assert_every_write_refused(site: &Site) {
    assert_eq!(site.write(INITIATE, off()).await, Some(DENIED));
    assert_eq!(site.write(ACCEPT, off()).await, Some(DENIED));
    assert_eq!(site.command(Command::VALIDATE_CHANGES).await, Some(DENIED));
    // The value is not looked at before the decision.
    assert_eq!(site.command(Command::RESTART_PORT).await, Some(DENIED));
    site.assert_untouched().await;
}

/// §6.3: with no policy installed every kind is refused, and counted.
#[tokio::test]
async fn no_policy_refuses_every_sc_port_change() {
    let (spy, _guard) = crate::server::warn_spy::WarnSpy::install();
    let site = site(None).await;
    assert_every_write_refused(&site).await;
    let counters = site.f.server.sc_port_decision_counters();
    let denied = |deny_total| ScPortKindCounters {
        allow_total: 0,
        deny_total,
    };
    assert_eq!(counters.direct_initiate, denied(1));
    assert_eq!(counters.direct_accept, denied(1));
    assert_eq!(counters.command, denied(2));
    // §6.10: a refusal is logged, throttled, and recorded as a failed write.
    let warned = spy.warnings();
    let refusals = |warning: &&crate::server::warn_spy::Warning| {
        warning.message == "BACnet/SC port change refused"
    };
    assert_eq!(warned.iter().filter(refusals).count(), 1, "{warned:?}");
    let records = site.records().await;
    assert_eq!(records.len(), 4, "{records:?}");
    for record in &records {
        assert_eq!(record.operation, AuditOperation::WRITE);
        assert_eq!(record.target_object, Some(port()));
        assert_eq!(record.result, Some(DENIED));
    }
    site.stop().await;
}

/// §6.3: allowing every mutation allows no SC port change. Neither does a
/// policy that decides no mutations, and `DenyAll` refuses even one the
/// SC decision would allow.
#[tokio::test]
async fn a_policy_that_allows_every_mutation_still_refuses_sc_port_changes() {
    let allow_mutations = site(Some(FnPolicy::new().mutation(|_| true))).await;
    assert_every_write_refused(&allow_mutations).await;
    allow_mutations.stop().await;

    let decides_nothing = site(Some(FnPolicy::new())).await;
    assert_every_write_refused(&decides_nothing).await;
    decides_nothing.stop().await;

    // A policy of the application's own that never mentions the decision
    // gets the trait's answer.
    struct MutationsOnly;
    impl crate::ServerPolicy for MutationsOnly {
        fn authorize_mutation(&self, _: &crate::mutation::MutationAuthorizationContext) -> bool {
            true
        }
    }
    let mut own = site(None).await;
    own.f.server.config_mut().policy = Some(Arc::new(MutationsOnly));
    assert_every_write_refused(&own).await;
    own.stop().await;

    let mut deny_all = site(Some(policy(|_| true))).await;
    deny_all.f.server.config_mut().mutation_policy = crate::mutation::MutationPolicy::DenyAll;
    assert_every_write_refused(&deny_all).await;
    deny_all.stop().await;
}

/// §6.5 and §6.10: a write the policy allows waits for activation. The
/// policy is told the port and the kind and never the value; the write is
/// recorded as any write is.
#[tokio::test]
async fn a_granted_write_waits_for_activation() {
    let asked = Arc::new(StdMutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let site = site(Some(policy(move |context| {
        seen.lock().unwrap().push((context.port, context.kind));
        context.kind == Kind::DirectInitiate
    })))
    .await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    assert_eq!(site.read(INITIATE).await, off());
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(true));
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    // The grant is for that kind alone.
    assert_eq!(site.write(ACCEPT, off()).await, Some(DENIED));
    assert_eq!(site.read(ACCEPT).await, PropertyValue::Boolean(true));
    assert_eq!(
        *asked.lock().unwrap(),
        [(2, Kind::DirectInitiate), (2, Kind::DirectAccept)]
    );
    let counters = site.f.server.sc_port_decision_counters();
    assert_eq!(counters.direct_initiate.allow_total, 1);
    assert_eq!(counters.direct_accept.deny_total, 1);
    let records = site.records().await;
    assert_eq!(records.len(), 2, "{records:?}");
    assert_eq!(records[0].operation, AuditOperation::WRITE);
    assert_eq!(records[0].target_object, Some(port()));
    assert_eq!(records[0].result, None);
    assert_eq!(records[1].result, Some(DENIED));
    site.stop().await;
}

/// §6.4: each WritePropertyMultiple element needs its own decision. The
/// element the policy refuses is refused where the handler reaches it;
/// the one before it, allowed, waits.
#[tokio::test]
async fn each_write_property_multiple_element_needs_its_own_decision() {
    let site = site(Some(policy(|context| context.kind == Kind::DirectAccept))).await;
    let mut request = BytesMut::new();
    WritePropertyMultipleRequest {
        list_of_write_access_specs: vec![WriteAccessSpecification {
            object_identifier: port(),
            list_of_properties: vec![
                element(ACCEPT, encoded(&off())),
                element(INITIATE, encoded(&off())),
            ],
        }],
    }
    .encode(&mut request)
    .unwrap();
    let service = ConfirmedServiceChoice::WRITE_PROPERTY_MULTIPLE;
    let reply = dispatch(&site.f.server, service, request.freeze()).await;
    let Apdu::Error(error) = &reply else {
        panic!("an Error, not {reply:?}");
    };
    assert_eq!((error.error_class, error.error_code), DENIED);
    assert_eq!(site.read(ACCEPT).await, off());
    assert_eq!(site.read(INITIATE).await, PropertyValue::Boolean(true));
    let counters = site.f.server.sc_port_decision_counters();
    assert_eq!(counters.direct_accept.allow_total, 1);
    assert_eq!(counters.direct_initiate.deny_total, 1);
    site.stop().await;
}

/// §6.4 and §6.11: an object writing for a peer carries no token. A peer
/// allowed every mutation and every SC port change starts CMD-1, whose
/// action writes the port; the port refuses it. The generic local write,
/// which a Channel, a Schedule and a Timer use as well, is refused the
/// same way.
#[tokio::test]
async fn an_object_writing_for_a_peer_cannot_change_the_sc_port() {
    let site = site(Some(policy(|_| true))).await;
    let command = oid(ObjectType::COMMAND, 1);
    let start = wp(
        command,
        PropertyIdentifier::PRESENT_VALUE,
        encoded(&PropertyValue::Unsigned(1)),
        None,
    );
    let reply = dispatch(
        &site.f.server,
        ConfirmedServiceChoice::WRITE_PROPERTY,
        start,
    )
    .await;
    assert!(matches!(reply, Apdu::SimpleAck(_)), "{reply:?}");
    // The run ends, its one write failed.
    for _ in 0..200 {
        let db = site.f.server.db.read().await;
        let object = db.get(&command).unwrap();
        let running = object.read_property(PropertyIdentifier::IN_PROCESS, None);
        if running.unwrap() == PropertyValue::Boolean(false) {
            break;
        }
        drop(db);
        tokio::task::yield_now().await;
    }
    let db = site.f.server.db.read().await;
    let object = db.get(&command).unwrap();
    let successful = object.read_property(PropertyIdentifier::ALL_WRITES_SUCCESSFUL, None);
    assert_eq!(successful.unwrap(), PropertyValue::Boolean(false));
    drop(db);
    site.assert_untouched().await;

    let source = crate::LocalCommandSource::ServerDevice;
    let local = (site.f.server)
        .write_local(&port(), INITIATE, None, off(), None, source)
        .await;
    let refused = local.expect_err("refused").remote();
    assert_eq!(
        refused,
        Some(RemoteError::Error {
            class: ErrorClass::PROPERTY,
            code: ErrorCode::WRITE_ACCESS_DENIED
        })
    );
    site.assert_untouched().await;
    assert_eq!(
        site.f.server.sc_port_decision_counters(),
        Default::default()
    );
    site.stop().await;
}

/// §6.9: a granted peer runs VALIDATE_CHANGES and is told the other
/// values are not the port's.
#[tokio::test]
async fn a_granted_peer_validates_through_command() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.command(Command::VALIDATE_CHANGES).await, None);
    let out_of_range = (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE);
    assert_eq!(site.command(Command::IDLE).await, Some(out_of_range));
    assert_eq!(site.command(Command::DISCONNECT).await, Some(out_of_range));
    let unsupported = (
        ErrorClass::PROPERTY,
        ErrorCode::OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED,
    );
    assert_eq!(site.command(Command::RESTART_PORT).await, Some(unsupported));
    let wrong_type = site.write(PropertyIdentifier::COMMAND, off()).await;
    assert_eq!(
        wrong_type,
        Some((ErrorClass::PROPERTY, ErrorCode::INVALID_DATA_TYPE))
    );
    assert_eq!(
        site.read(PropertyIdentifier::COMMAND).await,
        PropertyValue::Enumerated(Command::IDLE.to_raw())
    );
    site.assert_untouched().await;
    site.stop().await;
}

/// §6.3, §6.5 and §6.11: the password alone activates nothing, and the
/// `Activate` decision is refused by default. With a value waiting, a
/// right password is refused under no policy, under one that allows every
/// mutation, under one that allows every SC change but `Activate`, and
/// under `DenyAll`, for ACTIVATE_CHANGES and for WARMSTART: the handler
/// does not run, the link is not touched and the value keeps waiting. Each
/// refusal is recorded.
#[tokio::test]
async fn a_password_alone_never_activates_sc_changes() {
    use crate::mutation::MutationPolicy::{DenyAll, Permissive};
    let mut site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    let refusing = [
        ("no policy", None, Permissive),
        (
            "mutations only",
            Some(FnPolicy::new().mutation(|_| true)),
            Permissive,
        ),
        (
            "all but Activate",
            Some(policy(|context| context.kind != Kind::Activate)),
            Permissive,
        ),
        ("DenyAll", Some(policy(|_| true)), DenyAll),
    ];
    for (name, installed, mode) in refusing {
        let config = site.f.server.config_mut();
        config.policy = installed.map(|policy| Arc::new(policy) as Arc<dyn crate::ServerPolicy>);
        config.mutation_policy = mode;
        for state in [State::ACTIVATE_CHANGES, State::WARMSTART] {
            assert_eq!(
                site.reinitialize(state).await,
                Some(DENIED),
                "{name} {state:?}"
            );
            assert_eq!(site.restarts.load(Ordering::SeqCst), 0, "{name}");
            assert_eq!(site.link.activated.load(Ordering::SeqCst), 0, "{name}");
            assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(true));
            assert_eq!(site.read(INITIATE).await, off());
        }
    }
    assert_eq!(
        site.f
            .server
            .sc_port_decision_counters()
            .activate
            .deny_total,
        8
    );
    let records = site.records().await;
    let general = |record: &&BACnetAuditNotification| record.operation == AuditOperation::GENERAL;
    let refusals: Vec<_> = records.iter().filter(general).collect();
    assert_eq!(refusals.len(), 8, "{records:?}");
    assert_eq!(refusals[0].target_object, Some(port()));
    assert_eq!(refusals[0].result, Some(DENIED));
    // A COLDSTART activates nothing, so it asks nothing.
    assert_eq!(site.reinitialize(State::COLDSTART).await, None);
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(true));
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    site.stop().await;
}

/// §6.5 and §6.10: with the `Activate` decision the waiting values go
/// into effect, once, after the handler; the policy is told what waits
/// and for which generation; the activation is recorded as a GENERAL
/// operation on the port.
#[tokio::test]
async fn an_allowed_activation_puts_the_values_into_effect() {
    let asked = Arc::new(StdMutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let site = site(Some(policy(move |context| {
        if context.kind == Kind::Activate {
            let waiting = (context.pending.clone(), context.generation.is_some());
            seen.lock().unwrap().push(waiting);
        }
        true
    })))
    .await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    assert_eq!(*asked.lock().unwrap(), [(vec![Kind::DirectInitiate], true)]);
    assert_eq!(site.restarts.load(Ordering::SeqCst), 1);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(false));
    assert_eq!(site.read(INITIATE).await, off());
    let records = site.records().await;
    let record = records.last().unwrap();
    assert_eq!(record.operation, AuditOperation::GENERAL);
    assert_eq!(record.target_object, Some(port()));
    assert_eq!(record.result, None);
    let comment = record.target_comment.as_deref().unwrap();
    assert!(comment.contains("Network Port 2"), "{comment}");
    // With nothing waiting the policy is not asked again.
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    assert_eq!(asked.lock().unwrap().len(), 1);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    site.stop().await;
}

/// §6.5 step 5: a granted write that lands between a password-only
/// request's first pass, which saw nothing waiting and so asked nothing,
/// and its guard is not activated: the request is refused for want of a
/// decision, before the handler.
#[tokio::test]
async fn a_write_granted_after_the_ahead_pass_is_not_activated() {
    let activations = Arc::new(AtomicUsize::new(0));
    let asked = Arc::clone(&activations);
    let site = site(Some(policy(move |context| {
        if context.kind == Kind::Activate {
            asked.fetch_add(1, Ordering::SeqCst);
        }
        true
    })))
    .await;
    let pause = &site.f.server.sc_ports.after_ahead_pass;
    pause.arm();
    let lands_between = async {
        pause.reached().await;
        let written = site.write(INITIATE, off()).await;
        pause.resume();
        written
    };
    let (reply, written) = tokio::join!(site.reinitialize(State::WARMSTART), lands_between);
    assert_eq!(written, None);
    assert_eq!(reply, Some(DENIED));
    assert_eq!(activations.load(Ordering::SeqCst), 0, "nothing was asked");
    assert_eq!(site.restarts.load(Ordering::SeqCst), 0);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(true));
    assert_eq!(
        site.f
            .server
            .sc_port_decision_counters()
            .activate
            .deny_total,
        1
    );
    site.stop().await;
}

/// §6.5: the decision is for one change generation. A granted write that
/// lands while the policy is being asked moves the counter, and the
/// activation is refused under the guard: neither value goes into effect.
#[tokio::test]
async fn an_activation_decided_for_an_older_generation_is_refused() {
    let site = site(Some(policy(|_| true))).await;
    assert_eq!(site.write(INITIATE, off()).await, None);
    // The decision is made, for the generation the first pass copied.
    let pause = &site.f.server.sc_ports.after_decision;
    pause.arm();
    let lands_between = async {
        pause.reached().await;
        let written = site.write(ACCEPT, off()).await;
        pause.resume();
        written
    };
    let (reply, written) = tokio::join!(site.reinitialize(State::ACTIVATE_CHANGES), lands_between);
    assert_eq!(written, None);
    assert_eq!(reply, Some(DENIED));
    assert_eq!(site.restarts.load(Ordering::SeqCst), 0);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 0);
    assert_eq!(site.read(PENDING).await, PropertyValue::Boolean(true));
    let counters = site.f.server.sc_port_decision_counters().activate;
    assert_eq!((counters.allow_total, counters.deny_total), (1, 1));
    // Asked again, for what waits now, it goes in.
    assert_eq!(site.reinitialize(State::ACTIVATE_CHANGES).await, None);
    assert_eq!(site.link.activated.load(Ordering::SeqCst), 1);
    site.stop().await;
}

#[path = "sc_port_activation_tests.rs"]
mod activation;
#[path = "sc_port_api_tests.rs"]
mod api;
#[cfg(feature = "sc-tls")]
#[path = "sc_port_file_tests.rs"]
mod files;
#[path = "sc_port_file_unjudged_tests.rs"]
mod files_unjudged;
#[path = "sc_port_change_guard_tests.rs"]
mod guard;
#[cfg(feature = "sc-tls")]
#[path = "sc_port_live_tests.rs"]
mod live;
#[path = "sc_port_start_tests.rs"]
mod start;
