//! Deterministic write failure/cancellation seam with a real TLS incumbent.
use super::super::super::{
    DirectFrame, DirectWarnings, DirectWs, DirectWsRead, bounded_handshake, serve_handshake,
};
use super::*;
use crate::sc::failed_requests::FirstFailure;
use std::sync::Arc;
use tokio::sync::oneshot;

struct Read(Option<Vec<u8>>);
impl DirectWsRead for Read {
    async fn next_frame(&mut self) -> Option<Result<DirectFrame, String>> {
        self.0
            .take()
            .map(|data| Ok(DirectFrame::Binary(Bytes::from(data))))
    }
}
struct Write {
    entered: Option<oneshot::Sender<()>>,
    fail: bool,
}
impl DirectWs for Write {
    type Read = Read;
    async fn send_ping(&mut self, _payload: &[u8]) -> Result<(), ()> {
        Ok(())
    }
    async fn send_data(&mut self, bytes: &[u8]) -> Result<(), ()> {
        assert_eq!(
            decode_sc_message(&Bytes::copy_from_slice(bytes))
                .unwrap()
                .function,
            ScFunction::ConnectAccept
        );
        self.entered.take().unwrap().send(()).unwrap();
        if self.fail {
            Err(())
        } else {
            std::future::pending().await
        }
    }
    async fn send_close(&mut self, _status: Option<u16>) -> Result<(), ()> {
        Ok(())
    }
}

#[tokio::test]
async fn failed_cancelled_timed_out_accept_preserves_real_tls_incumbent() {
    let ca = TestCa::generate();
    let (mut listener, mut rx) = start_listener(&ca, |c| c.with_max_established_peers(1)).await;
    let (old, _) = connect_claim(&listener, &ca, DIAL_VMAC, DIAL_UUID).await;
    // The contender is the incumbent's own holder, so its claim gets as far
    // as the Accept (#2954).
    let mut conn = ScConnection::new(DIAL_VMAC, DIAL_UUID);
    let mut buf = BytesMut::new();
    encode_sc_message(
        &mut buf,
        &conn.build_direct_encapsulated_npdu(NPDU, &[]).unwrap(),
    );
    old.send(buf.freeze()).await.unwrap();
    let holder = rx.recv().await.unwrap().provenance.principal().unwrap();
    let config = DirectAcceptConfig::new(
        loopback_addr(),
        LISTENER_VMAC,
        LISTENER_UUID,
        ca.node_config(vec!["localhost".into()]),
    )
    .with_max_established_peers(1);
    for mode in 0..3 {
        let mut conn = ScConnection::new([0x23; 6], DIAL_UUID);
        let mut buf = BytesMut::new();
        encode_sc_message(&mut buf, &conn.build_connect_request());
        let mut read = Read(Some(buf.to_vec()));
        let (entered, barrier) = oneshot::channel();
        let mut write = Write {
            entered: Some(entered),
            fail: mode == 0,
        };
        let warnings = DirectWarnings::default();
        {
            let first = FirstFailure::default();
            let future = serve_handshake(
                &mut write,
                &mut read,
                &config,
                crate::sc::direct_membership::DirectSession::for_tests_as(loopback_addr(), holder),
                (&listener.membership, &first),
                &warnings,
            );
            tokio::pin!(future);
            if mode == 0 {
                assert!(future.await.is_none());
            } else {
                tokio::select! { _ = barrier => {}, _ = &mut future => panic!("send must wait") }
                assert_eq!(listener.membership.counts(), (1, 1));
                if mode == 2 {
                    assert!(
                        tokio::time::timeout(Duration::from_millis(1), &mut future)
                            .await
                            .is_err()
                    );
                }
                // Dropping the pinned future is explicit caller cancellation.
            }
        }
        assert_eq!(listener.membership.counts(), (1, 0));
        assert_routable(&old, &mut rx, DIAL_VMAC).await;
    }
    listener.stop().await;
}

/// #1950: peers that open connections and send an undecodable or oversized
/// Connect-Request over and over warn once per interval through the
/// listener's connection throttle, however many connections they use.
#[tokio::test(start_paused = true)]
async fn repeated_bad_handshakes_warn_once_per_interval() {
    use crate::sc::direct_membership::DirectMembership;
    use crate::warn_throttle::WARNING_INTERVAL;
    let ca = TestCa::generate();
    let config = DirectAcceptConfig::new(
        loopback_addr(),
        LISTENER_VMAC,
        LISTENER_UUID,
        ca.node_config(vec!["localhost".into()]),
    );
    let membership = Arc::new(DirectMembership::default());
    let warnings = DirectWarnings::default();
    let oversized = vec![0; usize::from(crate::sc_limits::DEFAULT_MAX_BVLC_LENGTH) + 1];
    for frame in [vec![0xff], oversized, vec![0xff, 0xff]] {
        let mut write = Write {
            entered: None,
            fail: true,
        };
        let mut read = Read(Some(frame));
        let first = FirstFailure::default();
        let handshake = serve_handshake(
            &mut write,
            &mut read,
            &config,
            crate::sc::direct_membership::DirectSession::for_tests(loopback_addr()),
            (&membership, &first),
            &warnings,
        );
        assert!(handshake.await.is_none());
    }
    assert_eq!(warnings.connection.note(), None, "inside the interval");
    tokio::time::advance(WARNING_INTERVAL).await;
    assert_eq!(
        warnings.connection.note(),
        Some(4),
        "the first warned; two held back, the check above, and this one"
    );
    assert_eq!(membership.counts(), (0, 0));
}

#[test]
fn generation_survives_owner_restarts_and_late_cleanup_cannot_erase_successor() {
    use crate::sc::direct_membership::{Claim, DirectMembership, DirectRole};
    use std::sync::Arc;
    let registry = Arc::new(DirectMembership::default());
    let a = registry
        .reserve(
            Claim::unverified(DIAL_UUID, DIAL_VMAC),
            LISTENER_UUID,
            LISTENER_VMAC,
            DirectRole::Accepted,
            1,
        )
        .unwrap()
        .commit();
    let b = registry
        .reserve(
            Claim::unverified(DIAL_UUID, [0x23; 6]),
            LISTENER_UUID,
            LISTENER_VMAC,
            DirectRole::Accepted,
            1,
        )
        .unwrap()
        .commit();
    assert_ne!(a.generation, b.generation);
    assert!(a.with_current(|| panic!("stale NPDU callback")).is_none());
    a.retire();
    drop(a);
    assert!(b.is_current());
    let last = b.generation;
    drop(b);
    drop(registry);
    let restarted = Arc::new(DirectMembership::default());
    let c = restarted
        .reserve(
            Claim::unverified(DIAL_UUID, DIAL_VMAC),
            LISTENER_UUID,
            LISTENER_VMAC,
            DirectRole::Accepted,
            1,
        )
        .unwrap()
        .commit();
    assert!(c.generation > last);
}

/// A writer that takes nothing: every send waits for ever.
struct Stalled;
impl DirectWs for Stalled {
    type Read = Read;
    async fn send_ping(&mut self, _payload: &[u8]) -> Result<(), ()> {
        std::future::pending().await
    }
    async fn send_data(&mut self, _bytes: &[u8]) -> Result<(), ()> {
        std::future::pending().await
    }
    async fn send_close(&mut self, _status: Option<u16>) -> Result<(), ()> {
        Ok(())
    }
}

/// The listener refuses a Connect-Request, or NAKs a malformed one, and
/// the connect wait runs out while the NAK is still being written (#2852):
/// the attempt's entry keeps why it was refused, not the timeout. A peer
/// that sends nothing is kept as the timeout.
#[tokio::test(start_paused = true)]
async fn a_timeout_does_not_replace_the_cause_the_handshake_kept() {
    use crate::sc::direct_membership::{DirectMembership, DirectSession};
    use bacnet_types::enums::{ErrorClass, ErrorCode};
    let ca = TestCa::generate();
    let config = DirectAcceptConfig::new(
        loopback_addr(),
        LISTENER_VMAC,
        LISTENER_UUID,
        ca.node_config(vec!["localhost".into()]),
    );
    // A request claiming the listener's own VMAC is refused; one an octet
    // short is malformed.
    let mut conn = ScConnection::new(LISTENER_VMAC, DIAL_UUID);
    let mut refused = BytesMut::new();
    encode_sc_message(&mut refused, &conn.build_connect_request());
    let short = refused[..refused.len() - 1].to_vec();
    let duplicate = (ErrorClass::COMMUNICATION, ErrorCode::NODE_DUPLICATE_VMAC);
    let incomplete = (ErrorClass::COMMUNICATION, ErrorCode::MESSAGE_INCOMPLETE);
    let timeout = (ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT);
    let cases = [
        (Some(refused.to_vec()), duplicate, "Connect-Request refused"),
        (Some(short), incomplete, "malformed Connect-Request"),
    ];
    for (frame, error, details) in cases {
        let records = Arc::new(crate::sc::port_records::ScPortRecorder::new());
        let membership = Arc::new(DirectMembership::recording(records.clone()));
        let first = FirstFailure::default();
        let (mut write, mut read) = (Stalled, Read(frame));
        let warnings = DirectWarnings::default();
        let handshake = bounded_handshake(
            &mut write,
            &mut read,
            &config,
            DirectSession::for_tests(loopback_addr()),
            (&membership, &first),
            &warnings,
        );
        // The paused clock runs the connect wait out once the write stalls.
        assert!(handshake.await.is_none());
        let failed = records.failed_requests();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].error, error);
        assert_eq!(failed[0].error_details.as_deref(), Some(details));
        assert!(!first.take(), "a cause was kept for the attempt");
    }
    // Nothing kept by the handshake: the wait running out is the cause.
    struct Silent;
    impl DirectWsRead for Silent {
        async fn next_frame(&mut self) -> Option<Result<DirectFrame, String>> {
            std::future::pending().await
        }
    }
    struct Quiet;
    impl DirectWs for Quiet {
        type Read = Silent;
        async fn send_ping(&mut self, _payload: &[u8]) -> Result<(), ()> {
            Ok(())
        }
        async fn send_data(&mut self, _bytes: &[u8]) -> Result<(), ()> {
            Ok(())
        }
        async fn send_close(&mut self, _status: Option<u16>) -> Result<(), ()> {
            Ok(())
        }
    }
    let records = Arc::new(crate::sc::port_records::ScPortRecorder::new());
    let membership = Arc::new(DirectMembership::recording(records.clone()));
    let (first, warnings) = (FirstFailure::default(), DirectWarnings::default());
    let (mut write, mut read) = (Quiet, Silent);
    let session = DirectSession::for_tests(loopback_addr());
    let recorder = (&membership, &first);
    let handshake = bounded_handshake(&mut write, &mut read, &config, session, recorder, &warnings);
    assert!(handshake.await.is_none());
    let failed = records.failed_requests();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].error, timeout);
}
