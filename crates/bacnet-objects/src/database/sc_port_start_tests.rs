//! A BACnet/SC port's start from storage (#2852, design note §6.6): the
//! stored set goes in force only with its owner's token for the port's
//! start, all or none: the link's swap, the copy in effect, both enables
//! and the certificate Files.
use super::*;
use bacnet_encoding::constructed::sc_port::decode_health;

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
        false,
        true,
    )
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
    db.start_sc_port_internal(change, &stored(), &[], swap(link), expired)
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
