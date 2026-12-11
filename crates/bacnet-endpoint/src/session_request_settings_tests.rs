//! A session's request settings (#2928): `RequestSettings` makes the checks
//! at the node's build, the client role waits by them, and a node's
//! segment timeout stays its identity's. One set in the settings must equal
//! the identity's, or the build is refused; a silent client uses its own.
use super::*;
use crate::session::RequestSettings;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_types::enums::Segmentation;

/// A node over a loopback link with `requests`: a silent client, or one
/// with `identity` as its Device.
fn node(
    requests: RequestSettings,
    identity: Option<crate::DeviceIdentity>,
) -> crate::NodeBuilder<Prebuilt<LoopbackTransport>> {
    let (transport, _peer) = LoopbackTransport::pair(vec![1], vec![2]);
    let node = Node::builder(Prebuilt::new(transport)).requests(requests);
    match identity {
        Some(identity) => node.device(identity),
        None => node.silent_client(),
    }
}

async fn session(
    requests: RequestSettings,
    identity: Option<crate::DeviceIdentity>,
) -> Node<LoopbackTransport> {
    node(requests, identity)
        .build()
        .await
        .expect("the settings are in range")
}

/// What the build of a node with `identity` refuses `requests` with.
fn refused_with(requests: RequestSettings, identity: Option<crate::DeviceIdentity>) -> String {
    match node(requests, identity).prepare().map(drop) {
        Err(refused) => match refused.into_parts().0 {
            Error::InvalidConfig(refusal) => refusal.to_string(),
            other => panic!("unexpected error {other:?}"),
        },
        Ok(()) => panic!("{requests:?} must be refused"),
    }
}

fn refused(requests: RequestSettings) -> String {
    refused_with(requests, None)
}

fn identity() -> crate::DeviceIdentity {
    crate::DeviceIdentity::new(2928, 42)
        .unwrap()
        .with_apdu_segment_timeout_ms(7_300)
}

#[tokio::test]
async fn a_session_makes_the_request_settings_checks() {
    assert_eq!(
        refused(RequestSettings::new().with_apdu_timeout(Duration::ZERO)),
        "APDU timeout 0 ms: must be 1 ms to 4294967295 ms"
    );
    assert_eq!(
        refused(RequestSettings::new().with_apdu_timeout(Duration::from_millis(1 << 32))),
        "APDU timeout 4294967296 ms: must be 1 ms to 4294967295 ms"
    );
    assert_eq!(
        refused(RequestSettings::new().with_segment_timeout(Duration::ZERO)),
        "APDU segment timeout 0 ms: must be 1 ms to 4294967295 ms"
    );
    assert_eq!(
        refused(RequestSettings::new().with_apdu_timeout(Duration::from_micros(2_500))),
        "APDU timeout: must be a whole number of milliseconds"
    );
    assert_eq!(
        refused(RequestSettings::new().with_min_request_interval(Duration::from_secs(3_601))),
        "minimum request interval 3601000 ms: must be at most 3600000 ms"
    );
}

/// The client role takes the session's settings whole.
#[tokio::test]
async fn the_client_role_waits_by_the_sessions_settings() {
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_millis(1_234))
        .with_apdu_retries(1)
        .with_segment_timeout(Duration::from_millis(900))
        .with_min_request_interval(Duration::from_millis(20));
    let session = session(requests, None).await;
    assert_eq!(session.client_config.requests, requests);
}

/// With an identity that segments, the client's segment timeout is the
/// identity's, whatever the settings left unset; the other three stay the
/// settings'.
#[tokio::test]
async fn a_nodes_segment_timeout_is_its_identitys() {
    let requests = RequestSettings::new()
        .with_apdu_timeout(Duration::from_millis(1_234))
        .with_apdu_retries(1);
    let session = session(requests, Some(identity())).await;
    let client = session.client_config.requests;
    assert_eq!(client.segment_timeout(), Duration::from_millis(7_300));
    assert_eq!(client.apdu_timeout(), Duration::from_millis(1_234));
    assert_eq!(client.apdu_retries(), 1);
    assert!(session.check_segment_timeout().is_ok());

    // An identity that does not segment leaves the client none: its APDU
    // timeout.
    let unsegmented = identity().with_segmentation(Segmentation::NO_SEGMENTATION);
    let session = self::session(requests, Some(unsegmented)).await;
    assert!(!session.client_config.requests.segment_timeout_is_set());
}

/// A segment timeout set in the settings must be the identity's: the build
/// is refused. (Before #2617 PR 5b the start refused it, before the link
/// started.)
#[tokio::test]
async fn a_segment_timeout_that_differs_from_the_identitys_is_refused() {
    let differs = RequestSettings::new().with_segment_timeout(Duration::from_millis(900));
    assert_eq!(
        refused_with(differs, Some(identity())),
        "a node's segment timeout is its identity's \
         APDU_Segment_Timeout (7300 ms): the request settings set another (900 ms)"
    );

    // The same one is taken, and so is one on a node with no identity.
    let agrees = RequestSettings::new().with_segment_timeout(Duration::from_millis(7_300));
    let mut session = self::session(agrees, Some(identity())).await;
    session.start().await.expect("the settings agree");
    session.stop().await.unwrap();

    let mut silent = self::session(differs, None).await;
    assert_eq!(
        silent.client_config.requests.segment_timeout(),
        Duration::from_millis(900)
    );
    silent.start().await.expect("no identity to differ from");
    silent.stop().await.unwrap();
}
