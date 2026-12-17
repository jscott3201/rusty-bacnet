//! A BACnet/SC port's start from storage (#2852, design note §6.6): the
//! stored set goes in force only with its owner's token for the port's
//! start, all or none: the link's swap, the copy in effect, both enables
//! and the certificate Files.
use super::*;
use crate::network_port::{ScHubFunction, ScPortInForce, ScPortProfile};
use bacnet_encoding::constructed::sc_port::decode_health;
use bacnet_types::sc_port::{ScHubFunctionStatus, ScPortBeforeDial, ScPortCertificatePems};

fn pem(body: &str) -> Vec<u8> {
    alloc::format!("-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----\n").into_bytes()
}

/// A set an earlier activation stored: direct initiate off, the issuer in
/// the second slot.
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

/// [`stored`], run whole, with nothing kept beside it.
fn in_force(running: ScPortSnapshot) -> ScPortInForce {
    ScPortInForce {
        running,
        kept: None,
    }
}

/// Port 2's Files, as `served` names them: the operational certificate's,
/// then the two issuers'.
fn file(index: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::FILE, 2000 + index).unwrap()
}

fn holds(db: &ObjectDatabase, index: u32) -> Vec<u8> {
    let file = db.get(&file(index)).unwrap();
    file.file_storage()
        .unwrap()
        .read_stream(0, 1 << 16)
        .unwrap()
        .data
}

/// What a link builds for a start: a swap that counts once it is made.
fn swap(link: &Link) -> Option<Box<dyn ScPortSwap>> {
    Some(link.prepare(&ScPortChanges::default()).unwrap())
}

fn start(
    db: &mut ObjectDatabase,
    change: ScPortChange<'_>,
    link: &Link,
    expired: Option<&ScPortRefusal>,
) -> Result<(), Error> {
    db.start_sc_port_internal(change, &in_force(stored()), &[], swap(link), expired)
        .map(ScPortReconnect::run)
}

/// The port as it stood before the start: nothing stored in force, the
/// Files empty, nothing swapped.
fn assert_unstarted(db: &ObjectDatabase, link: &Link, generation: u64) {
    assert_eq!(link.activated.load(Ordering::SeqCst), 0);
    assert_eq!(holds(db, 0), Vec::<u8>::new());
    assert_eq!(holds(db, 2), Vec::<u8>::new());
    assert_ne!(db.sc_port_snapshot_internal(&port(2)), Some(stored()));
    assert_eq!(db.sc_port_generation_internal(&port(2)), Some(generation));
}

/// The stored set goes in force with the owner's token: swapped in, the
/// copy in effect, the enables and the Files; nothing waits, and the
/// generation moves on.
#[test]
fn a_start_puts_the_stored_set_in_force() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let before = db.sc_port_generation_internal(&port(2)).unwrap();
    let change = ScPortChange::new_internal(&owner, port(2), Kind::Start);
    start(&mut db, change, &link, None).unwrap();
    assert_eq!(link.activated.load(Ordering::SeqCst), 1);
    assert_eq!(db.sc_port_snapshot_internal(&port(2)), Some(stored()));
    assert_eq!(holds(&db, 0), stored().operational_certificate);
    assert_eq!(holds(&db, 1), Vec::<u8>::new());
    assert_eq!(holds(&db, 2), stored().issuer_certificates[1]);
    assert_eq!(read(&db, 2, P::SC_DIRECT_CONNECT_INITIATE_ENABLE), off());
    assert_eq!(
        read(&db, 2, P::SC_DIRECT_CONNECT_ACCEPT_ENABLE),
        PropertyValue::Boolean(true)
    );
    assert_eq!(read(&db, 2, P::CHANGES_PENDING), off());
    assert_eq!(db.sc_port_generation_internal(&port(2)), Some(before + 1));
    assert!(db.sc_ports_pending_internal().is_empty());
}

/// Only the owner's token for the port's start puts a set in force:
/// another lease, another kind, another port, and the start kind on a
/// row are refused, and nothing changes.
#[test]
fn a_start_needs_its_own_token() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let generation = db.sc_port_generation_internal(&port(2)).unwrap();
    let stranger = Arc::new(());
    for change in [
        ScPortChange::new_internal(&stranger, port(2), Kind::Start),
        ScPortChange::new_internal(&owner, port(2), Kind::Activate),
        ScPortChange::new_internal(&owner, port(3), Kind::Start),
    ] {
        assert_eq!(code(start(&mut db, change, &link, None)), DENIED);
        assert_unstarted(&db, &link, generation);
    }
    let on = PropertyValue::Boolean(true);
    let refused = apply(
        &mut db,
        &owner,
        Kind::Start,
        P::SC_DIRECT_CONNECT_INITIATE_ENABLE,
        on,
    );
    assert_eq!(code(refused), DENIED);
    assert_unstarted(&db, &link, generation);
}

/// All or none: a certificate a File can't hold refuses before the swap,
/// and a swap the link refuses leaves the copy in effect and the Files.
#[test]
fn a_start_that_fails_part_way_changes_nothing() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let generation = db.sc_port_generation_internal(&port(2)).unwrap();
    let mut unframed = stored();
    unframed.issuer_certificates[1] = b"not a certificate".to_vec();
    let change = ScPortChange::new_internal(&owner, port(2), Kind::Start);
    let unframed = in_force(unframed);
    let refused = db.start_sc_port_internal(change, &unframed, &[], swap(&link), None);
    assert!(
        matches!(refused, Err(Error::InvalidConfig(_))),
        "{refused:?}"
    );
    assert_unstarted(&db, &link, generation);

    link.refuse_swap.store(true, Ordering::SeqCst);
    let change = ScPortChange::new_internal(&owner, port(2), Kind::Start);
    let refused = start(&mut db, change, &link, None);
    let invalid = (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA);
    assert_eq!(code(refused), invalid);
    assert_unstarted(&db, &link, generation);
}

/// The start's refusal of a date alone is what Command_Validation_Result
/// reads, its words printable and bounded, until the next validation.
#[test]
fn a_date_the_start_ran_past_is_shown_until_the_next_validation() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let words = alloc::format!("expired\t{}", "y".repeat(WORDY));
    let expired = ScPortRefusal::new(
        (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_EXPIRED),
        words,
    )
    .with_property(P::OPERATIONAL_CERTIFICATE_FILE);
    let change = ScPortChange::new_internal(&owner, port(2), Kind::Start);
    start(&mut db, change, &link, Some(&expired)).unwrap();
    let health = |db: &ObjectDatabase| {
        let PropertyValue::ApplicationData(octets) = read(db, 2, P::COMMAND_VALIDATION_RESULT)
        else {
            panic!("a BACnetHealth");
        };
        decode_health(&octets, 0).unwrap().0
    };
    let shown = health(&db);
    assert_eq!(shown.result, expired.error);
    assert_eq!(shown.property, Some(P::OPERATIONAL_CERTIFICATE_FILE));
    let details = shown.details.unwrap();
    assert!(details.starts_with("expired"), "{details}");
    assert!(details.chars().count() <= MAX_ERROR_DETAILS, "{details}");
    assert!(details.bytes().all(|b| b.is_ascii_graphic() || b == b' '));
    validate(&mut db, &owner).unwrap();
    let success = (ErrorClass::OBJECT, ErrorCode::SUCCESS);
    assert_eq!(health(&db).result, success);
}

/// The certificates the link was built with.
fn link_names() -> ScPortCertificatePems {
    ScPortCertificatePems::new(pem("QnVpbHQ"), [pem("T3RoZXI"), Vec::new()])
}

/// §6.6: each part of a record runs or gives way by its own mark. The
/// certificates a change stored run, and the configuration's give way to
/// the link's; the same for the two settings, whatever the other part's
/// mark. A port that lends its hub runs the link's certificates and keeps
/// the ones a change stored, so what its storage is to hold has them
/// still, and takes the settings as any port does.
#[test]
fn each_part_of_a_record_wins_by_its_own_mark() {
    let built = [true, true];
    let (configured, changed) = (ScPortOrigin::Configured, ScPortOrigin::Changed);
    for (certificates, settings, lends_hub) in [
        (configured, configured, false),
        (configured, changed, false),
        (changed, configured, false),
        (changed, changed, false),
        (configured, configured, true),
        (configured, changed, true),
        (changed, configured, true),
        (changed, changed, true),
    ] {
        let mut record = stored();
        (record.certificates_origin, record.settings_origin) = (certificates, settings);
        let set = ScPortInForce::over(Some(record), Ok(link_names()), built, lends_hub).unwrap();
        let case = (certificates, settings, lends_hub);

        let stored_pems = stored().certificates();
        let runs_stored = certificates == changed && !lends_hub;
        let runs = if runs_stored {
            stored_pems.clone()
        } else {
            link_names()
        };
        assert_eq!(set.certificates(), runs, "{case:?}");
        let mark = if runs_stored { changed } else { configured };
        assert_eq!(set.running.certificates_origin, mark, "{case:?}");
        let kept = (certificates == changed && lends_hub).then(|| stored_pems.clone());
        assert_eq!(set.kept, kept, "{case:?}");
        let enables = if settings == changed {
            [false, true]
        } else {
            built
        };
        assert_eq!(set.direct_connect(), enables, "{case:?}");
        assert_eq!(set.runs_a_change(), runs_stored || settings == changed);

        // What storage holds next: the marks as they were, with a change's
        // values as it stored them and the configuration's as they are now.
        let next = set.record();
        assert_eq!(next.certificates_origin, certificates, "{case:?}");
        assert_eq!(next.settings_origin, settings, "{case:?}");
        let holds = if certificates == changed {
            stored_pems
        } else {
            link_names()
        };
        assert_eq!(next.certificates(), holds, "{case:?}");
        assert_eq!([next.direct_initiate, next.direct_accept], enables);
    }
}

/// The link's own refusal is the start's wherever the link's certificates
/// are to run, and never where a change's are. An enable on for a function
/// the link was not built for is refused whoever stored it.
#[test]
fn a_set_the_link_could_not_run_is_refused_before_it_is_asked() {
    let none = || Err(ScPortRefusal::unfit("no certificates named"));
    let over =
        |stored, built, lends_hub| ScPortInForce::over(Some(stored), none(), built, lends_hub);
    let changed = stored();
    assert!(over(changed.clone(), [false, true], false).is_ok());
    let refused = over(changed.clone(), [false, true], true);
    assert!(refused.is_err(), "a lent hub's port runs the link's");
    let mut settings_alone = changed.clone();
    settings_alone.certificates_origin = ScPortOrigin::Configured;
    assert!(over(settings_alone, [false, true], false).is_err());
    assert!(ScPortInForce::over(None, none(), [false, true], false).is_err());

    // Accept is stored on.
    let set = over(changed.clone(), [false, true], false).unwrap();
    let changes = set.to_dial().unwrap();
    assert_eq!(changes.certificates, Some(stored().certificates()));
    assert_eq!(changes.direct_initiate, Some(false));
    assert_eq!(changes.direct_accept, Some(true));
    let refused = over(changed.clone(), [true, false], false).unwrap_err();
    assert_eq!(refused.property, Some(P::SC_DIRECT_CONNECT_ACCEPT_ENABLE));
    // Whoever stored it: a lent hub's port takes the settings too.
    let mut lent = changed;
    lent.certificates_origin = ScPortOrigin::Configured;
    let link = || Ok(link_names());
    let refused = ScPortInForce::over(Some(lent), link(), [true, false], true).unwrap_err();
    assert_eq!(refused.property, Some(P::SC_DIRECT_CONNECT_ACCEPT_ENABLE));
}

/// A link before its first dial, as an application hands one over: the
/// settings it will start with and the certificates it names.
struct BeforeDial(ScPortSettings);

impl ScPortBeforeDial for BeforeDial {
    fn settings(&self) -> ScPortSettings {
        self.0.clone()
    }

    fn certificates(&self) -> Result<ScPortCertificatePems, ScPortRefusal> {
        Ok(link_names())
    }

    fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal> {
        Ok(Vec::new())
    }

    fn restore_stored(&self, _: &ScPortChanges) -> Result<Option<ScPortRefusal>, ScPortRefusal> {
        unreachable!("the helper asks the link nothing but what it names")
    }
}

/// A hub function a port lends, with nothing to say of itself.
struct LentHub;

impl ScHubFunctionStatus for LentHub {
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

/// The one public call an application makes before its own link's first
/// dial: with nothing stored, or a record a start saved, the link runs what
/// it was built with and nothing is put in force; storage is to hold that,
/// marked as the configuration's. A change stored runs, the functions the
/// link was built for come from its settings, and a setting stored on for
/// one it wasn't is refused.
#[test]
fn an_application_works_out_its_link_before_the_first_dial() {
    let mut settings = ScPortSettings::default();
    settings.direct_initiate = true;
    let link = BeforeDial(settings);
    let declared = ScPortProfile::default();
    let lent = declared
        .clone()
        .with_hub_function(ScHubFunction::new(Arc::new(LentHub)));
    let built = ScPortSnapshot::new(
        ScPortOrigin::Configured,
        link_names().operational,
        link_names().issuers,
        ScPortOrigin::Configured,
        true,
        false,
    );
    let mut saved = stored();
    (saved.certificates_origin, saved.settings_origin) =
        (ScPortOrigin::Configured, ScPortOrigin::Configured);
    for stored in [None, Some(saved)] {
        let set = ScPortInForce::before_dial(stored, &link, &declared).unwrap();
        assert_eq!(set.to_dial(), None);
        assert_eq!(set.record(), built);
        assert!(!set.runs_a_change());
    }

    let mut certificates_alone = stored();
    certificates_alone.settings_origin = ScPortOrigin::Configured;
    let set =
        ScPortInForce::before_dial(Some(certificates_alone.clone()), &link, &declared).unwrap();
    let dial = set.to_dial().unwrap();
    assert_eq!(dial.certificates, Some(stored().certificates()));
    assert_eq!(
        (dial.direct_initiate, dial.direct_accept),
        (Some(true), Some(false))
    );
    assert_eq!(set.record().certificates_origin, ScPortOrigin::Changed);

    // A lent hub's port: the link's certificates run, the stored ones stay.
    let set = ScPortInForce::before_dial(Some(certificates_alone), &link, &lent).unwrap();
    assert_eq!(set.to_dial(), None);
    assert_eq!(set.kept(), Some(&stored().certificates()));
    assert_eq!(set.record().certificates(), stored().certificates());

    // Accept stored on, and the link isn't built to accept.
    let refused = ScPortInForce::before_dial(Some(stored()), &link, &declared).unwrap_err();
    assert_eq!(refused.property, Some(P::SC_DIRECT_CONNECT_ACCEPT_ENABLE));
}

/// The certificates a port keeps and doesn't run, since it lends its hub,
/// stay in what its storage is to hold, and nowhere else: the copy in
/// effect and the Files are what it runs. A setting activated beside them
/// marks the settings alone and leaves them there.
#[test]
fn kept_certificates_stay_in_what_storage_holds() {
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let mut record = stored();
    record.settings_origin = ScPortOrigin::Configured;
    let set = ScPortInForce::over(Some(record), Ok(link_names()), [true, true], true).unwrap();
    let change = ScPortChange::new_internal(&owner, port(2), Kind::Start);
    (db.start_sc_port_internal(change, &set, &[], swap(&link), None))
        .map(ScPortReconnect::run)
        .unwrap();
    let running = |db: &ObjectDatabase| db.sc_port_certificates_internal(&port(2)).cloned();
    assert_eq!(running(&db), Some(link_names()));
    assert_eq!(holds(&db, 0), link_names().operational);
    let mut expected = stored();
    (expected.settings_origin, expected.direct_initiate) = (ScPortOrigin::Configured, true);
    assert_eq!(
        db.sc_port_snapshot_internal(&port(2)),
        Some(expected.clone())
    );

    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    apply(&mut db, &owner, Kind::DirectInitiate, row, off()).unwrap();
    let pending = prepared(&db);
    (expected.settings_origin, expected.direct_initiate) = (ScPortOrigin::Changed, false);
    let waits = db.sc_ports_pending_internal().remove(0);
    assert_eq!(*waits.stored(), expected, "before it takes effect");
    activate(&mut db, &owner, pending).unwrap();
    assert_eq!(db.sc_port_snapshot_internal(&port(2)), Some(expected));
    assert_eq!(running(&db), Some(link_names()));
    assert!(db.sc_port_certificates_internal(&port(9)).is_none());
}
