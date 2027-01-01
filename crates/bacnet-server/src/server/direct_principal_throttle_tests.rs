//! The password throttle over real direct TLS (#2954): a direct BACnet/SC
//! peer's bucket is its verified certificate's, whatever VMAC it claims,
//! and a routed request keeps the source it claims.
use super::*;
use crate::server::{PasswordFailureLimit, PasswordThrottle};
use bacnet_services::device_mgmt::DeviceCommunicationControlRequest;
use bacnet_types::enums::EnableDisable;

const RIGHT: &str = "lab-pass";
const OTHER_MAC: [u8; 6] = [0x23; 6];
const OTHER_UUID: [u8; 16] = [8; 16];

/// An ENABLE request, which changes nothing when it is accepted.
fn dcc(password: &str, invoke: u8) -> Apdu {
    let mut payload = BytesMut::new();
    DeviceCommunicationControlRequest {
        time_duration: None,
        enable_disable: EnableDisable::ENABLE,
        password: Some(password.into()),
    }
    .encode(&mut payload)
    .unwrap();
    confirmed(
        ConfirmedServiceChoice::DEVICE_COMMUNICATION_CONTROL,
        invoke,
        payload.freeze(),
    )
}

/// Two wrong passwords per source, none back within a test, and a global
/// bucket that never runs out.
fn config() -> ServerConfig {
    ServerConfig {
        dcc_policy: DccPolicy::RequirePassword,
        dcc_password: Some(RIGHT.into()),
        password_throttle: PasswordThrottle {
            per_source: PasswordFailureLimit {
                capacity: 2,
                refill_interval_ms: 86_400_000,
            },
            global: PasswordFailureLimit {
                capacity: 65_535,
                refill_interval_ms: 1,
            },
            max_sources: 16,
        },
        ..Default::default()
    }
}

fn password_failure(response: &Apdu) -> bool {
    matches!(response, Apdu::Error(e) if e.error_class == ErrorClass::SECURITY && e.error_code == ErrorCode::PASSWORD_FAILURE)
}

impl Fixture {
    /// Send `request` from `peer`, as its own or from routed `source`, and
    /// read the answer on that peer's socket.
    async fn ask(&mut self, peer: &mut Peer, request: &Apdu, source: Option<NpduAddress>) -> Apdu {
        self.current_peer = Some(peer.ws.clone());
        let admitted = self.capture_from(peer, request, source).await;
        self.feed(admitted).await;
        self.response().await
    }
}

#[tokio::test]
async fn one_certificate_has_one_bucket_across_vmacs() {
    let ca = TestCa::new();
    let mut f = Fixture::with_peers(&ca, config(), database(Arc::default()), 2).await;
    let (a_tls, b_tls) = (ca.tls("a"), ca.tls("b"));

    // A spends its two guesses under one VMAC.
    let mut a = f.peer(a_tls.clone()).await;
    for invoke in [1, 2] {
        assert!(password_failure(
            &f.ask(&mut a, &dcc("guess", invoke), None).await
        ));
    }
    let counters = f.server.dcc_outcome_counters();
    assert_eq!(
        (counters.password_failure_total, counters.throttled_total),
        (2, 0)
    );

    // Reconnecting under a new VMAC opens no fresh bucket: the right
    // password is refused as a wrong one is, by the throttle.
    let mut a = f.peer_as(a_tls, OTHER_MAC, PEER_UUID).await;
    assert!(password_failure(&f.ask(&mut a, &dcc(RIGHT, 3), None).await));
    let counters = f.server.dcc_outcome_counters();
    assert_eq!(
        (counters.password_failure_total, counters.throttled_total),
        (2, 1)
    );
    assert_eq!(f.server.dcc_outcomes.passwords.sources(), 1);

    // Another certificate under the VMAC A spent its guesses from has its
    // own bucket, full.
    let mut b = f.peer_as(b_tls, PEER_MAC, OTHER_UUID).await;
    assert!(matches!(
        f.ask(&mut b, &dcc(RIGHT, 4), None).await,
        Apdu::SimpleAck(_)
    ));

    // A request A only forwards is charged to the routed source it names,
    // not to A's empty bucket: a wrong password there is compared, not
    // throttled.
    let routed = NpduAddress {
        network: 123,
        mac_address: MacAddr::from_slice(&[3]),
    };
    assert!(password_failure(
        &f.ask(&mut a, &dcc("guess", 5), Some(routed)).await
    ));
    let counters = f.server.dcc_outcome_counters();
    assert_eq!(
        (counters.password_failure_total, counters.throttled_total),
        (3, 1)
    );
    assert_eq!(f.server.dcc_outcomes.passwords.sources(), 2);
    f.stop().await;
}
