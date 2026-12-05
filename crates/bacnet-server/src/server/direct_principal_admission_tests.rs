//! Per-peer shares over real direct TLS (#2936): a direct BACnet/SC peer's
//! share of request admission and of the segmented senders follows the
//! certificate its handshake verified, not the VMAC it claims. A routed
//! source behind a direct peer keeps its network and address as its key.
use super::*;
use crate::server::RequestAdmissionCounters;
use bacnet_services::read_property::ReadPropertyRequest;

const OTHER_MAC: [u8; 6] = [0x33; 6];
const OTHER_UUID: [u8; 16] = [8; 16];

/// A long object name: read with a 50-octet APDU, its answer is segmented.
fn long_name() -> String {
    "segmented ".repeat(30)
}

fn read(object: ObjectIdentifier, property: PropertyIdentifier, invoke: u8) -> Apdu {
    let mut body = BytesMut::new();
    ReadPropertyRequest {
        object_identifier: object,
        property_identifier: property,
        property_array_index: None,
    }
    .encode(&mut body);
    confirmed(ConfirmedServiceChoice::READ_PROPERTY, invoke, body.freeze())
}

/// A ReadProperty whose handler waits for the database lock a test holds:
/// the request stays in flight until the test lets go.
fn held_read(invoke: u8) -> Apdu {
    read(
        ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap(),
        PropertyIdentifier::PRESENT_VALUE,
        invoke,
    )
}

/// A ReadProperty of the long name from a requester that takes 50-octet
/// APDUs in segments. Its sender stays live until its first segment is
/// acknowledged, which no test does.
fn segmented_read(invoke: u8) -> Apdu {
    let Apdu::ConfirmedRequest(mut request) =
        read(csv_oid(), PropertyIdentifier::OBJECT_NAME, invoke)
    else {
        unreachable!()
    };
    request.segmented_response_accepted = true;
    request.max_apdu_length = 50;
    Apdu::ConfirmedRequest(request)
}

async fn fixture(ca: &TestCa, policy: RequestAdmissionPolicy, peers: usize) -> Fixture {
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        CharacterStringValueObject::new(1, long_name()).unwrap(),
    ))
    .unwrap();
    let config = ServerConfig {
        device: bacnet_objects::DeviceIdentity::default()
            .with_segmentation(Segmentation::SEGMENTED_BOTH),
        request_admission_policy: policy,
        discovery_policy: DiscoveryPolicy::unlimited(),
        ..Default::default()
    };
    Fixture::with_peers(ca, config, db, peers).await
}

/// The counters once the server has admitted or refused `decided`
/// confirmed requests.
async fn confirmed_decided(f: &Fixture, decided: u64) -> RequestAdmissionCounters {
    bounded(async {
        loop {
            let counters = f.server.request_admission_counters();
            if counters.confirmed_admitted_total + counters.confirmed_overloaded_total == decided {
                return counters;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
}

fn refused_at_share(response: &Apdu, invoke: u8, reason: AbortReason) -> bool {
    matches!(response, Apdu::Abort(abort)
        if abort.sent_by_server && abort.invoke_id == invoke && abort.abort_reason == reason)
}

fn first_segment(response: &Apdu, invoke: u8) -> bool {
    matches!(response, Apdu::ComplexAck(ack)
        if ack.segmented && ack.invoke_id == invoke && ack.sequence_number == Some(0))
}

fn one_confirmed_per_peer() -> RequestAdmissionPolicy {
    RequestAdmissionPolicy {
        max_confirmed_in_flight_per_peer: 1,
        ..Default::default()
    }
}

fn one_segmented_response_per_peer() -> RequestAdmissionPolicy {
    RequestAdmissionPolicy {
        max_segmented_responses_per_peer: 1,
        ..Default::default()
    }
}

/// Two certificate holders that claim one VMAC (and one UUID, so the second
/// replaces the first's connection) each have a share of their own: the
/// first's request still in flight doesn't count against the second, whose
/// own second request is refused.
#[tokio::test]
async fn different_certificates_claiming_one_vmac_have_separate_request_shares() {
    let ca = TestCa::new();
    let mut f = fixture(&ca, one_confirmed_per_peer(), 1).await;
    let db = Arc::clone(&f.server.db);
    let held = db.write().await;

    let mut a = f.peer(ca.tls("a")).await;
    let from_a = f.capture_from(&mut a, &held_read(1), None).await;
    let mut b = f.peer(ca.tls("b")).await;
    let from_b = f.capture_from(&mut b, &held_read(2), None).await;
    let again_from_b = f.capture_from(&mut b, &held_read(3), None).await;
    assert_eq!(from_a.source_mac, from_b.source_mac);
    assert_ne!(from_a.provenance.principal(), from_b.provenance.principal());

    f.feed(from_a).await;
    f.feed(from_b).await;
    let counters = confirmed_decided(&f, 2).await;
    assert_eq!(counters.confirmed_active, 2, "B has a share of its own");
    assert_eq!(counters.confirmed_peer_overloaded_total, 0);

    f.feed(again_from_b).await;
    let counters = confirmed_decided(&f, 3).await;
    assert_eq!(counters.confirmed_active, 2);
    assert_eq!(counters.confirmed_peer_overloaded_total, 1);
    assert!(refused_at_share(
        &f.response().await,
        3,
        AbortReason::OUT_OF_RESOURCES
    ));

    drop(held);
    f.active(0).await;
    assert_eq!(f.server.request_tasks.peer_entries(), [0; 3]);
    f.stop().await;
}

/// One certificate connected twice, under two VMACs and UUIDs, has one
/// share: a request in flight on the first connection counts against the
/// second.
#[tokio::test]
async fn one_certificate_under_two_vmacs_has_one_request_share() {
    let ca = TestCa::new();
    let mut f = fixture(&ca, one_confirmed_per_peer(), 2).await;
    let db = Arc::clone(&f.server.db);
    let held = db.write().await;

    let tls = ca.tls("a");
    let mut first = f.peer(tls.clone()).await;
    let from_first = f.capture_from(&mut first, &held_read(1), None).await;
    let mut second = f.peer_as(tls, OTHER_MAC, OTHER_UUID).await;
    let from_second = f.capture_from(&mut second, &held_read(2), None).await;
    assert_ne!(from_first.source_mac, from_second.source_mac);
    assert_eq!(
        from_first.provenance.principal(),
        from_second.provenance.principal()
    );
    // Two connections, so two identities, of one principal.
    assert_ne!(
        from_first.provenance.direct_sc_identity(),
        from_second.provenance.direct_sc_identity()
    );

    f.feed(from_first).await;
    f.feed(from_second).await;
    let counters = confirmed_decided(&f, 2).await;
    assert_eq!(counters.confirmed_active, 1, "a new VMAC is no new share");
    assert_eq!(counters.confirmed_peer_overloaded_total, 1);
    assert!(refused_at_share(
        &f.response().await,
        2,
        AbortReason::OUT_OF_RESOURCES
    ));

    drop(held);
    f.active(0).await;
    f.stop().await;
}

/// One certificate that leaves and comes back under a new VMAC, while a
/// request of its first connection is still in flight, comes back to the
/// same share. The second connection claims the first's UUID, so the
/// listener, which keeps one peer here, admits it whether or not it has
/// seen the first socket close yet.
#[tokio::test]
async fn one_certificate_reconnecting_under_a_new_vmac_keeps_its_request_share() {
    let ca = TestCa::new();
    let mut f = fixture(&ca, one_confirmed_per_peer(), 1).await;
    let db = Arc::clone(&f.server.db);
    let held = db.write().await;

    let tls = ca.tls("a");
    let mut first = f.peer(tls.clone()).await;
    let from_first = f.capture_from(&mut first, &held_read(1), None).await;
    f.feed(from_first).await;
    let counters = confirmed_decided(&f, 1).await;
    assert_eq!(counters.confirmed_active, 1);
    drop(first);
    f.current_peer = None;

    let mut second = f.peer_as(tls, OTHER_MAC, PEER_UUID).await;
    let from_second = f.capture_from(&mut second, &held_read(2), None).await;
    f.feed(from_second).await;
    let counters = confirmed_decided(&f, 2).await;
    assert_eq!(counters.confirmed_active, 1, "the share it left is its own");
    assert_eq!(counters.confirmed_peer_overloaded_total, 1);
    assert!(refused_at_share(
        &f.response().await,
        2,
        AbortReason::OUT_OF_RESOURCES
    ));

    drop(held);
    f.active(0).await;
    f.stop().await;
}

/// Unconfirmed requests follow the same key: one certificate under two
/// VMACs has one share of the unconfirmed handlers. A Who-Is waits for the
/// database lock the test holds.
#[tokio::test]
async fn one_certificate_under_two_vmacs_has_one_unconfirmed_share() {
    let ca = TestCa::new();
    let policy = RequestAdmissionPolicy {
        max_unconfirmed_in_flight_per_peer: 1,
        ..Default::default()
    };
    let mut f = fixture(&ca, policy, 2).await;
    let db = Arc::clone(&f.server.db);
    let held = db.write().await;
    let who_is = Apdu::UnconfirmedRequest(UnconfirmedRequestPdu {
        service_choice: UnconfirmedServiceChoice::WHO_IS,
        service_request: Bytes::new(),
    });

    let tls = ca.tls("a");
    let mut first = f.peer(tls.clone()).await;
    let from_first = f.capture_from(&mut first, &who_is, None).await;
    let mut second = f.peer_as(tls, OTHER_MAC, OTHER_UUID).await;
    let from_second = f.capture_from(&mut second, &who_is, None).await;
    f.feed(from_first).await;
    f.feed(from_second).await;
    let counters = bounded(async {
        loop {
            let counters = f.server.request_admission_counters();
            if counters.unconfirmed_admitted_total + counters.unconfirmed_overloaded_total == 2 {
                return counters;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert_eq!(counters.unconfirmed_active, 1, "a new VMAC is no new share");
    assert_eq!(counters.unconfirmed_peer_overloaded_total, 1);

    drop(held);
    f.stop().await;
}

/// A routed source that a direct peer forwards keeps its network and
/// address as its key, whichever certificate forwards it, and that key is
/// not the forwarding peer's own.
#[tokio::test]
async fn a_routed_source_behind_a_direct_peer_keeps_its_routed_share() {
    let ca = TestCa::new();
    let mut f = fixture(&ca, one_confirmed_per_peer(), 1).await;
    let db = Arc::clone(&f.server.db);
    let held = db.write().await;

    // `capture` names the routed source network 123, address 3.
    let mut a = f.peer(ca.tls("a")).await;
    let through_a = f.capture(&mut a, &held_read(1)).await;
    let mut b = f.peer(ca.tls("b")).await;
    let through_b = f.capture(&mut b, &held_read(2)).await;
    let from_b = f.capture_from(&mut b, &held_read(3), None).await;

    f.feed(through_a).await;
    f.feed(through_b).await;
    let counters = confirmed_decided(&f, 2).await;
    assert_eq!(counters.confirmed_active, 1, "one routed source, one share");
    assert_eq!(counters.confirmed_peer_overloaded_total, 1);
    assert!(refused_at_share(
        &f.response().await,
        2,
        AbortReason::OUT_OF_RESOURCES
    ));

    f.feed(from_b).await;
    let counters = confirmed_decided(&f, 3).await;
    assert_eq!(counters.confirmed_active, 2, "the router's own share");
    assert_eq!(counters.confirmed_peer_overloaded_total, 1);

    drop(held);
    f.active(0).await;
    f.stop().await;
}

/// The segmented senders' share follows the same key: a second certificate
/// on the VMAC of a peer whose transfer is still live is answered, and
/// refused only past its own share.
#[tokio::test]
async fn different_certificates_claiming_one_vmac_have_separate_segmented_shares() {
    let ca = TestCa::new();
    let mut f = fixture(&ca, one_segmented_response_per_peer(), 1).await;

    let mut a = f.peer(ca.tls("a")).await;
    let from_a = f.capture_from(&mut a, &segmented_read(1), None).await;
    f.feed(from_a).await;
    assert!(first_segment(&f.response().await, 1));

    let mut b = f.peer(ca.tls("b")).await;
    let from_b = f.capture_from(&mut b, &segmented_read(2), None).await;
    f.feed(from_b).await;
    assert!(
        first_segment(&f.response().await, 2),
        "B has a share of its own"
    );
    assert_eq!(f.server.seg_ack_senders.peers_live(), 2);
    let counters = f.server.request_admission_counters();
    assert_eq!(counters.segmented_peer_overloaded_total, 0);

    let again_from_b = f.capture_from(&mut b, &segmented_read(3), None).await;
    f.feed(again_from_b).await;
    assert!(refused_at_share(
        &f.response().await,
        3,
        AbortReason::BUFFER_OVERFLOW
    ));
    let counters = f.server.request_admission_counters();
    assert_eq!(counters.segmented_peer_overloaded_total, 1);
    f.stop().await;
}

/// One certificate under two VMACs has one share of the segmented senders.
#[tokio::test]
async fn one_certificate_under_two_vmacs_has_one_segmented_share() {
    let ca = TestCa::new();
    let mut f = fixture(&ca, one_segmented_response_per_peer(), 2).await;

    let tls = ca.tls("a");
    let mut first = f.peer(tls.clone()).await;
    let from_first = f.capture_from(&mut first, &segmented_read(1), None).await;
    f.feed(from_first).await;
    assert!(first_segment(&f.response().await, 1));

    let mut second = f.peer_as(tls, OTHER_MAC, OTHER_UUID).await;
    let from_second = f.capture_from(&mut second, &segmented_read(2), None).await;
    f.feed(from_second).await;
    assert!(
        refused_at_share(&f.response().await, 2, AbortReason::BUFFER_OVERFLOW),
        "a new VMAC is no new share"
    );
    assert_eq!(f.server.seg_ack_senders.peers_live(), 1);
    let counters = f.server.request_admission_counters();
    assert_eq!(counters.segmented_peer_overloaded_total, 1);
    f.stop().await;
}
