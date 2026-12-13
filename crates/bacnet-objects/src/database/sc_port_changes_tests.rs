//! Changes to a BACnet/SC port (#2852, design note §6.4, §6.5 and §6.11):
//! every generic way in is refused, a change needs the owner's token for
//! exactly its target, written values wait, and only an activation
//! decided for the current change generation puts them into effect.
use super::*;
use crate::network_port::{
    NetworkPortObject, ScCertificateFiles, ScPortChange, ScPortChangeKind as Kind, ScPortProfile,
};
use bacnet_encoding::constructed::sc_port::decode_health;
use bacnet_types::enums::{
    NetworkPortCommand as Command, PropertyIdentifier as P, ScHubConnectorState,
};
use bacnet_types::primitives::PropertyValue;
use bacnet_types::sc_port::{ScPortChanges, ScPortRefusal, ScPortSettings, ScPortStatus};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// A link that initiates and accepts direct connections and takes changes,
/// counting what it is asked to put into effect.
#[derive(Default)]
struct Link {
    fixed: bool,
    refuse: AtomicBool,
    activated: AtomicUsize,
}

fn refusal() -> ScPortRefusal {
    let error = (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE);
    ScPortRefusal::new(error, "no listener").with_property(P::SC_DIRECT_CONNECT_ACCEPT_ENABLE)
}

impl ScPortStatus for Link {
    fn hub_connector_state(&self) -> ScHubConnectorState {
        ScHubConnectorState::CONNECTED_TO_PRIMARY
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
        !self.fixed
    }
    fn check(&self, _: &ScPortChanges) -> Result<(), ScPortRefusal> {
        match self.refuse.load(Ordering::SeqCst) {
            true => Err(refusal()),
            false => Ok(()),
        }
    }
    fn activate(&self, changes: &ScPortChanges) -> Result<(), ScPortRefusal> {
        self.check(changes)?;
        self.activated.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn port(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, instance).unwrap()
}

/// A database at claim 24 with the SC port 2 published over `link`,
/// owned by a server that answers ReinitializeDevice, and its lease.
fn served(link: &Arc<Link>) -> (ObjectDatabase, Arc<()>) {
    served_ports(&[2], link)
}

/// The same with the SC ports `ports`, all on the one link.
fn served_ports(ports: &[u32], link: &Arc<Link>) -> (ObjectDatabase, Arc<()>) {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    for instance in ports.iter().copied() {
        let name = format!("port-{instance}");
        // Each port names Files of its own.
        let base = 1000 * instance;
        let files = ScCertificateFiles {
            operational: base,
            issuers: [base + 1, base + 2],
            signing_request: base + 3,
        };
        let profile = ScPortProfile::default().with_certificate_files(files);
        let port = NetworkPortObject::new_sc_with_profile(instance, name, 7, [2; 6], 1476, profile)
            .unwrap();
        db.add(Box::new(port)).unwrap();
    }
    db.claim_past_sc_refusal_for_tests(ProtocolRevision::R24);
    let view: Arc<dyn ScPortStatus> = link.clone();
    db.publish_sc_ports_internal(Some(view), &Default::default(), [0; 16])
        .unwrap();
    let owner = db.own_sc_ports_internal(true).expect("SC ports held");
    (db, owner)
}

fn read(db: &ObjectDatabase, instance: u32, property: P) -> PropertyValue {
    (db.get(&port(instance)).unwrap())
        .read_property(property, None)
        .unwrap()
}

fn off() -> PropertyValue {
    PropertyValue::Boolean(false)
}

fn apply(
    db: &mut ObjectDatabase,
    owner: &Arc<()>,
    kind: Kind,
    property: P,
    value: PropertyValue,
) -> Result<(), Error> {
    let change = ScPortChange::new_internal(owner, port(2), kind);
    db.apply_sc_port_change_internal(change, &port(2), property, &value)
}

fn activate(db: &mut ObjectDatabase, owner: &Arc<()>, generation: u64) -> Result<(), Error> {
    let change = ScPortChange::new_internal(owner, port(2), Kind::Activate);
    db.activate_sc_port_changes_internal(change, &port(2), generation)
}

fn generation(db: &ObjectDatabase) -> u64 {
    db.sc_ports_pending_internal()[0].generation
}

fn code(result: Result<(), Error>) -> (ErrorClass, ErrorCode) {
    match result.expect_err("refused").remote() {
        Some(bacnet_types::error::RemoteError::Error { class, code }) => (class, code),
        other => panic!("expected an Error PDU, got {other:?}"),
    }
}

const DENIED: (ErrorClass, ErrorCode) = (ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED);
const NOT_DECIDED: (ErrorClass, ErrorCode) =
    (ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED);

/// §6.4: the generic entry points refuse every row a token could change,
/// and leave nothing waiting. This is what an object writing for a peer
/// (a Command's action list, a Channel, a Schedule, a Timer), a handler
/// and the local write API all reach, through `get_mut` too.
#[test]
fn a_write_with_no_token_is_refused_at_the_port() {
    let link = Arc::new(Link::default());
    let (mut db, _owner) = served(&link);
    for (property, value) in [
        (P::SC_DIRECT_CONNECT_INITIATE_ENABLE, off()),
        (P::SC_DIRECT_CONNECT_ACCEPT_ENABLE, off()),
        (
            P::COMMAND,
            PropertyValue::Enumerated(Command::VALIDATE_CHANGES.to_raw()),
        ),
    ] {
        let object = db.get_mut(&port(2)).unwrap();
        assert_eq!(
            code(object.write_property(property, None, value, None)),
            DENIED,
            "{property:?}"
        );
    }
    assert_eq!(
        read(&db, 2, P::CHANGES_PENDING),
        PropertyValue::Boolean(false)
    );
    assert!(db.sc_ports_pending_internal().is_empty());
}

/// §6.5: an accepted write waits. The row reads the value written,
/// Changes_Pending reads TRUE, the link is not asked to change, and
/// writing the value in effect back leaves nothing waiting.
#[test]
fn a_write_with_its_token_waits_for_activation() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    assert_eq!(read(&db, 2, row), PropertyValue::Boolean(true));

    apply(&mut db, &owner, Kind::DirectInitiate, row, off()).unwrap();
    assert_eq!(read(&db, 2, row), off());
    assert_eq!(
        read(&db, 2, P::CHANGES_PENDING),
        PropertyValue::Boolean(true)
    );
    assert_eq!(link.activated.load(Ordering::SeqCst), 0);
    let pending = db.sc_ports_pending_internal();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kinds, [Kind::DirectInitiate]);

    let on = PropertyValue::Boolean(true);
    apply(&mut db, &owner, Kind::DirectInitiate, row, on).unwrap();
    assert_eq!(
        read(&db, 2, P::CHANGES_PENDING),
        PropertyValue::Boolean(false)
    );
    // A value of the wrong datatype is refused and leaves nothing.
    let wrong = PropertyValue::Unsigned(0);
    let refused = apply(&mut db, &owner, Kind::DirectInitiate, row, wrong);
    assert_eq!(
        code(refused),
        (ErrorClass::PROPERTY, ErrorCode::INVALID_DATA_TYPE)
    );
    assert!(db.sc_ports_pending_internal().is_empty());
}

/// §6.4: the target is judged again under the guard. A token made for
/// another port, another row or another command value, or by another
/// owner, is refused and changes nothing.
#[test]
fn a_token_for_another_target_is_refused() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let initiate = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    let accept = P::SC_DIRECT_CONNECT_ACCEPT_ENABLE;
    let validate = PropertyValue::Enumerated(Command::VALIDATE_CHANGES.to_raw());

    // Another port: the token names port 3, the write touches port 2.
    let other_port = ScPortChange::new_internal(&owner, port(3), Kind::DirectInitiate);
    let refused = db.apply_sc_port_change_internal(other_port, &port(2), initiate, &off());
    assert_eq!(code(refused), DENIED);
    // Another row.
    let refused = apply(&mut db, &owner, Kind::DirectInitiate, accept, off());
    assert_eq!(code(refused), DENIED);
    // A row's token used for Command, and a Command token for a row.
    let refused = apply(
        &mut db,
        &owner,
        Kind::DirectInitiate,
        P::COMMAND,
        validate.clone(),
    );
    assert_eq!(code(refused), DENIED);
    let command = Kind::Command(Command::VALIDATE_CHANGES);
    assert_eq!(
        code(apply(&mut db, &owner, command, initiate, off())),
        DENIED
    );
    // Another command value than the one decided on.
    let idle = Kind::Command(Command::IDLE);
    assert_eq!(
        code(apply(&mut db, &owner, idle, P::COMMAND, validate)),
        DENIED
    );
    // An activation's token writes no row.
    assert_eq!(
        code(apply(&mut db, &owner, Kind::Activate, initiate, off())),
        DENIED
    );
    // Another owner: a lease this port was never given.
    let stranger = Arc::new(());
    let refused = apply(&mut db, &stranger, Kind::DirectInitiate, initiate, off());
    assert_eq!(code(refused), DENIED);

    assert!(db.sc_ports_pending_internal().is_empty());
    assert_eq!(read(&db, 2, initiate), PropertyValue::Boolean(true));
}

/// One owner at a time: while the server's lease is alive nothing that
/// holds the database can take the ports and mint tokens of its own, and
/// the server's tokens go on working. A lease made anywhere else is no
/// port's owner.
#[test]
fn the_ports_cannot_be_taken_while_their_owner_holds_them() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    assert!(db.own_sc_ports_internal(true).is_none());
    assert!(db.own_sc_ports_internal(false).is_none());
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    let forged = Arc::new(());
    let refused = apply(&mut db, &forged, Kind::DirectInitiate, row, off());
    assert_eq!(code(refused), DENIED);
    assert!(db.sc_ports_pending_internal().is_empty());
    // The refused takes changed nothing: the owner's token still works,
    // and the ports still take changes.
    apply(&mut db, &owner, Kind::DirectInitiate, row, off()).unwrap();
    assert_eq!(read(&db, 2, row), off());
}

/// A new owner takes the ports once the earlier lease is dropped, and
/// what the earlier owner left waiting needs the new owner's token.
#[test]
fn a_new_owner_takes_the_ports_once_the_lease_is_dropped() {
    let link = Arc::new(Link::default());
    let (mut db, first) = served(&link);
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    apply(&mut db, &first, Kind::DirectInitiate, row, off()).unwrap();
    let decided = generation(&db);
    drop(first);
    // With no owner alive no lease, however made, changes the ports.
    let stray = Arc::new(());
    assert_eq!(code(activate(&mut db, &stray, decided)), NOT_DECIDED);

    let second = db.own_sc_ports_internal(true).expect("the ports are free");
    activate(&mut db, &second, decided).unwrap();
    assert_eq!(link.activated.load(Ordering::SeqCst), 1);
}

/// The change generation never wraps: at the top of the counter a change
/// is refused, so a decision can't meet its own number again.
#[test]
fn a_change_at_the_top_of_the_generation_counter_is_refused() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    (db.builtin_sc_port_mut(&port(2)).unwrap()).set_sc_generation_for_tests(u64::MAX);
    let refused = apply(&mut db, &owner, Kind::DirectInitiate, row, off());
    assert_eq!(code(refused), DENIED);
    assert!(db.sc_ports_pending_internal().is_empty());
    assert_eq!(db.sc_port_generation_internal(&port(2)), Some(u64::MAX));
}

/// §6.4's table: `activate_network_port_changes`, which application code
/// may call, leaves a BACnet/SC port's values waiting, and so does the
/// port's own `activate_changes`.
#[test]
fn the_generic_activation_leaves_the_sc_port_pending() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let row = P::SC_DIRECT_CONNECT_ACCEPT_ENABLE;
    apply(&mut db, &owner, Kind::DirectAccept, row, off()).unwrap();

    db.check_network_port_changes().unwrap();
    assert_eq!(db.activate_network_port_changes().unwrap(), 0);
    let object = db.stored_as_mut::<NetworkPortObject>(&port(2)).unwrap();
    assert!(!object.activate_changes().unwrap());

    assert_eq!(link.activated.load(Ordering::SeqCst), 0);
    assert_eq!(
        read(&db, 2, P::CHANGES_PENDING),
        PropertyValue::Boolean(true)
    );
    assert_eq!(read(&db, 2, row), off());
}

/// §6.5: an activation goes in only for the change generation it was
/// decided for. A write that lands after the decision moves the counter,
/// and the activation is refused: nothing goes into effect, the link is
/// not asked, and both values stay waiting.
#[test]
fn an_activation_for_a_generation_that_moved_is_refused() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let initiate = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    apply(&mut db, &owner, Kind::DirectInitiate, initiate, off()).unwrap();
    let decided = generation(&db);

    let accept = P::SC_DIRECT_CONNECT_ACCEPT_ENABLE;
    apply(&mut db, &owner, Kind::DirectAccept, accept, off()).unwrap();
    assert_ne!(generation(&db), decided);

    assert_eq!(code(activate(&mut db, &owner, decided)), NOT_DECIDED);
    assert_eq!(link.activated.load(Ordering::SeqCst), 0);
    assert_eq!(db.sc_ports_pending_internal()[0].kinds.len(), 2);

    // Decided again, for what waits now, it goes in.
    let current = generation(&db);
    activate(&mut db, &owner, current).unwrap();
    assert_eq!(link.activated.load(Ordering::SeqCst), 1);
    assert_eq!(
        read(&db, 2, P::CHANGES_PENDING),
        PropertyValue::Boolean(false)
    );
    assert_eq!(read(&db, 2, initiate), off());
    assert_eq!(read(&db, 2, accept), off());
    // The same decision can't be used twice.
    apply(
        &mut db,
        &owner,
        Kind::DirectAccept,
        accept,
        PropertyValue::Boolean(true),
    )
    .unwrap();
    assert_eq!(code(activate(&mut db, &owner, current)), NOT_DECIDED);
}

/// An activation needs an activation's token, from the port's owner, for
/// this port.
#[test]
fn an_activation_without_its_own_token_is_refused() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    apply(&mut db, &owner, Kind::DirectInitiate, row, off()).unwrap();
    let current = generation(&db);

    let write = ScPortChange::new_internal(&owner, port(2), Kind::DirectInitiate);
    let refused = db.activate_sc_port_changes_internal(write, &port(2), current);
    assert_eq!(code(refused), NOT_DECIDED);
    let other_port = ScPortChange::new_internal(&owner, port(3), Kind::Activate);
    let refused = db.activate_sc_port_changes_internal(other_port, &port(2), current);
    assert_eq!(code(refused), NOT_DECIDED);
    assert_eq!(code(activate(&mut db, &Arc::new(()), current)), NOT_DECIDED);

    assert_eq!(link.activated.load(Ordering::SeqCst), 0);
    assert_eq!(
        read(&db, 2, P::CHANGES_PENDING),
        PropertyValue::Boolean(true)
    );
}

/// A link that refuses the values at activation leaves them waiting, and
/// the refusal is the one a B/IP port's activation draws.
#[test]
fn a_refused_activation_leaves_the_values_waiting() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let row = P::SC_DIRECT_CONNECT_ACCEPT_ENABLE;
    apply(&mut db, &owner, Kind::DirectAccept, row, off()).unwrap();
    link.refuse.store(true, Ordering::SeqCst);
    let current = generation(&db);

    let refused = activate(&mut db, &owner, current);
    assert_eq!(
        code(refused),
        (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA)
    );
    assert_eq!(link.activated.load(Ordering::SeqCst), 0);
    assert_eq!(
        read(&db, 2, P::CHANGES_PENDING),
        PropertyValue::Boolean(true)
    );
    assert_eq!(generation(&db), current);
}

/// §6.9: VALIDATE_CHANGES records the link's verdict on what waits and
/// changes nothing; Command reads IDLE; every other value is refused as
/// the note's table has it.
#[test]
fn command_validates_and_refuses_the_other_values() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let command = |db: &mut ObjectDatabase, value: Command| {
        let raw = PropertyValue::Enumerated(value.to_raw());
        apply(db, &owner, Kind::Command(value), P::COMMAND, raw)
    };
    let verdict = |db: &ObjectDatabase| {
        let PropertyValue::ApplicationData(octets) = read(db, 2, P::COMMAND_VALIDATION_RESULT)
        else {
            panic!("BACnetHealth octets");
        };
        let (health, end) = decode_health(&octets, 0).unwrap();
        assert_eq!(end, octets.len());
        health
    };
    assert_eq!(
        verdict(&db).result,
        (ErrorClass::OBJECT, ErrorCode::SUCCESS)
    );

    let row = P::SC_DIRECT_CONNECT_ACCEPT_ENABLE;
    apply(&mut db, &owner, Kind::DirectAccept, row, off()).unwrap();
    let before = generation(&db);
    link.refuse.store(true, Ordering::SeqCst);
    command(&mut db, Command::VALIDATE_CHANGES).unwrap();
    let health = verdict(&db);
    assert_eq!(health.result, refusal().error);
    assert_eq!(health.property, refusal().property);
    assert_eq!(health.details.as_deref(), Some("no listener"));
    assert_eq!(read(&db, 2, P::COMMAND), PropertyValue::Enumerated(0));
    assert_eq!(generation(&db), before, "validation changes nothing");
    assert_eq!(link.activated.load(Ordering::SeqCst), 0);

    link.refuse.store(false, Ordering::SeqCst);
    command(&mut db, Command::VALIDATE_CHANGES).unwrap();
    assert_eq!(
        verdict(&db).result,
        (ErrorClass::OBJECT, ErrorCode::SUCCESS)
    );
    assert_eq!(verdict(&db).property, None);

    let out_of_range = (ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE);
    let unsupported = (
        ErrorClass::PROPERTY,
        ErrorCode::OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED,
    );
    for (value, expected) in [
        (Command::IDLE, out_of_range),
        (Command::RENEW_FD_REGISTRATION, out_of_range),
        (Command::RESTART_SUBORDINATE_DISCOVERY, out_of_range),
        (Command::RENEW_DHCP, out_of_range),
        (Command::DISCONNECT, out_of_range),
        (Command::DISCARD_CHANGES, unsupported),
        (Command::RESTART_AUTONEGOTIATION, unsupported),
        (Command::RESTART_PORT, unsupported),
        (Command::GENERATE_CSR_FILE, unsupported),
        (Command::from_raw(700), unsupported),
    ] {
        assert_eq!(code(command(&mut db, value)), expected, "{value:?}");
    }
    assert_eq!(
        read(&db, 2, P::CHANGES_PENDING),
        PropertyValue::Boolean(true)
    );
}

/// A setting with no effect is refused, not ignored: a port whose link
/// can't change, or whose owner answers no ReinitializeDevice, takes no
/// change even with its owner's token, and lists its rows read-only with
/// no Command.
#[test]
fn a_port_that_cannot_activate_takes_no_change() {
    let fixed = Arc::new(Link {
        fixed: true,
        ..Link::default()
    });
    let (mut db, owner) = served(&fixed);
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    let kind = db.sc_port_change_kind_internal(&port(2), row, &off());
    assert_eq!(kind.unwrap(), None);
    assert_eq!(
        code(apply(&mut db, &owner, Kind::DirectInitiate, row, off())),
        DENIED
    );

    let link = Arc::new(Link::default());
    let (mut db, _) = served(&link);
    let owner = db.own_sc_ports_internal(false).unwrap();
    assert_eq!(
        code(apply(&mut db, &owner, Kind::DirectInitiate, row, off())),
        DENIED
    );
    let object = db.get(&port(2)).unwrap();
    let rows = object.property_metadata();
    assert!(rows.iter().all(|r| r.property_identifier != P::COMMAND));
    let writable = crate::property_metadata::PropertyWriteCapability::Always;
    let enable = rows.iter().find(|r| r.property_identifier == row).unwrap();
    assert_ne!(enable.write_capability, writable);

    // With both, the rows are writable and Command is served.
    let (db, _owner) = served(&link);
    let rows = db.get(&port(2)).unwrap().property_metadata();
    let enable = rows.iter().find(|r| r.property_identifier == row).unwrap();
    assert_eq!(enable.write_capability, writable);
    assert!(rows.iter().any(|r| r.property_identifier == P::COMMAND));
    assert!(
        rows.iter()
            .any(|r| r.property_identifier == P::COMMAND_VALIDATION_RESULT)
    );
}

/// A link that starts again runs with its own settings: publishing the
/// port drops what waited and moves the change generation on, so a
/// decision made before it activates nothing.
#[test]
fn a_publication_drops_what_waited() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    apply(&mut db, &owner, Kind::DirectInitiate, row, off()).unwrap();
    let decided = generation(&db);

    let view: Arc<dyn ScPortStatus> = link.clone();
    db.publish_sc_ports_internal(Some(view), &Default::default(), [0; 16])
        .unwrap();
    assert!(db.sc_ports_pending_internal().is_empty());
    assert_eq!(read(&db, 2, row), PropertyValue::Boolean(true));
    assert_eq!(code(activate(&mut db, &owner, decided)), NOT_DECIDED);
}

/// One link runs on one set of values, and each port keeps its own, so
/// two ports lent the same link view take no change of any kind: their
/// rows and Command are read-only, their certificate Files are no target
/// and read Read_Only TRUE, a token of their owner changes nothing, and
/// nothing reaches the link. A port alone on its link takes them all.
#[test]
fn ports_that_share_a_link_take_no_changes() {
    use crate::file::FileWriteStart;
    use crate::network_port::ScCertificateWrite as Write;
    let link = Arc::new(Link::default());
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    let file = |instance| ObjectIdentifier::new(ObjectType::FILE, instance).unwrap();
    let writable = |db: &ObjectDatabase, instance: u32| {
        let rows = db.get(&port(instance)).unwrap().property_metadata();
        let always = crate::property_metadata::PropertyWriteCapability::Always;
        let enable = rows.iter().find(|r| r.property_identifier == row).unwrap();
        let command = rows.iter().any(|r| r.property_identifier == P::COMMAND);
        (enable.write_capability == always, command)
    };
    let read_only = |db: &ObjectDatabase, instance: u32| {
        let object = db.get(&file(instance)).unwrap();
        object.read_property(P::READ_ONLY, None).unwrap() == PropertyValue::Boolean(true)
    };
    let pem = b"-----BEGIN CERTIFICATE-----\nbmV3\n-----END CERTIFICATE-----\n";

    let (mut db, owner) = served_ports(&[2, 3], &link);
    for instance in [2, 3] {
        let oid = port(instance);
        assert_eq!(writable(&db, instance), (false, false), "port {instance}");
        let token = |kind| ScPortChange::new_internal(&owner, oid, kind);
        let refused =
            db.apply_sc_port_change_internal(token(Kind::DirectInitiate), &oid, row, &off());
        assert_eq!(code(refused), DENIED);
        let validate = PropertyValue::Enumerated(Command::VALIDATE_CHANGES.to_raw());
        let kind = Kind::Command(Command::VALIDATE_CHANGES);
        let refused = db.apply_sc_port_change_internal(token(kind), &oid, P::COMMAND, &validate);
        assert_eq!(code(refused), DENIED);
        assert_eq!(
            db.sc_port_change_kind_internal(&oid, row, &off()).unwrap(),
            None
        );
        for (slot, kind) in [
            (0, Kind::OperationalCertificate),
            (1, Kind::IssuerCertificate(1)),
            (2, Kind::IssuerCertificate(2)),
        ] {
            let written = file(1000 * instance + slot);
            assert!(read_only(&db, written.instance_number()), "File {written}");
            assert_eq!(db.sc_certificate_file_internal(&written), None);
            let stream = Write::Stream {
                start: FileWriteStart::At(0),
                data: pem,
            };
            let refused = db.apply_sc_certificate_write_internal(token(kind), &written, stream);
            assert!(refused.is_err(), "File {written}");
        }
    }
    assert!(db.sc_ports_pending_internal().is_empty());
    assert_eq!(link.activated.load(Ordering::SeqCst), 0);

    // Alone on its link, the same port takes them.
    let (mut db, owner) = served(&link);
    assert_eq!(writable(&db, 2), (true, true));
    assert!(!read_only(&db, 2000));
    assert!(db.sc_certificate_file_internal(&file(2000)).is_some());
    apply(&mut db, &owner, Kind::DirectInitiate, row, off()).unwrap();
}
