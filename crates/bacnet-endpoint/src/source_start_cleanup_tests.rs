//! Post-start validation failure owns cleanup even when the caller cancels it.
//!
//! A source Reporter's node has a Device since #2617, whose identity gives
//! its client a maximum APDU every request can state, so the start can no
//! longer fail after the source Audit is installed: the cases that failed
//! there (a client-only session's client given a maximum APDU of 1) went
//! with the client-only session.
use super::*;
use bacnet_transport::test_transport::SendMode;
use tokio::sync::{Notify, Semaphore};

/// `inner` with a stop that tells `entered` and waits for a permit from
/// `gate` before the inner stop, and a drop counted in `drops`.
fn blocking_stop(
    inner: TestTransport,
    entered: Arc<Notify>,
    gate: Arc<Semaphore>,
    drops: Arc<AtomicUsize>,
) -> TestTransport {
    TestTransport::builder()
        .inner(inner)
        .unicast(SendMode::Forward)
        .broadcast(SendMode::Forward)
        .before_stop(move || {
            entered.notify_one();
            let gate = Arc::clone(&gate);
            async move {
                gate.acquire().await.unwrap().forget();
                Ok(())
            }
        })
        .on_drop(move || {
            drops.fetch_add(1, Ordering::SeqCst);
        })
        .build()
}

#[tokio::test]
async fn canceled_failed_start_retains_cleanup_until_stop_or_drop() {
    for finish_by_stop in [true, false] {
        let (inner, _peer) = LoopbackTransport::pair(vec![1], vec![2]);
        let observed = Arc::new(Observations::default());
        let entered = Arc::new(Notify::new());
        let gate = Arc::new(Semaphore::new(0));
        let drops = Arc::new(AtomicUsize::new(0));
        let transport = blocking_stop(
            observed_transport(inner, observed.clone()),
            entered.clone(),
            gate.clone(),
            drops.clone(),
        );
        let mut db = database();
        db.get_mut(&oid(ObjectType::DEVICE, 123))
            .unwrap()
            .device_authority_internal()
            .unwrap()
            .provision_audit_recipient(bacnet_types::constructed::BACnetRecipient::Address(
                bacnet_types::constructed::BACnetAddress {
                    network_number: 0,
                    mac_address: bacnet_types::MacAddr::from_slice(&[192, 168, 1, 255, 0xBA, 0xC0]),
                },
            ))
            .unwrap();
        let mut session = Node::builder(Prebuilt::new(transport))
            .device(crate::identity::DeviceIdentity::new(123, 42).unwrap())
            .server(read_only_server())
            .database(db)
            .source_audit_reporter(selected())
            .build()
            .await
            .unwrap();
        {
            let start = session.start();
            tokio::pin!(start);
            tokio::select! {
                result = &mut start => panic!("cleanup returned before gate: {result:?}"),
                () = entered.notified() => {}
            }
        }
        assert_eq!(
            session.lifecycle.load(Ordering::Acquire),
            Lifecycle::Stopping as u8
        );
        assert!(!session.is_running());
        assert!(session.client().is_err() && session.server().is_none());
        assert_eq!(session.active_leases(), 0);
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        assert!(session.start().await.is_err());
        assert!(session.source_recipient.is_none());
        {
            let db = session.database.as_ref().unwrap().read().await;
            assert!(!source(&db, selected()));
        }
        if finish_by_stop {
            gate.add_permits(1);
            session.stop().await.unwrap();
            assert_eq!(
                session.lifecycle.load(Ordering::Acquire),
                Lifecycle::Stopped as u8
            );
            assert_eq!(observed.stops.load(Ordering::SeqCst), 1);
        }
        let retained_db = session.database.as_ref().unwrap().clone();
        drop(session);
        tokio::time::timeout(Duration::from_secs(2), async {
            while drops.load(Ordering::SeqCst) != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let mut db = retained_db.write().await;
        assert!(!source(&db, selected()));
        assert!(db.remove(&selected()).is_ok());
        assert_eq!(observed.sends.load(Ordering::SeqCst), 0);
    }
}
