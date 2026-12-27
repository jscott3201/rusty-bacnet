use super::*;
use crate::tsm::CompletionOutcome;
use crate::tsm::test_support::{coordinated_tsm, register_on};
use bacnet_encoding::npdu::Npdu;
use bacnet_network::layer::ReceivedNetworkControl;
use bacnet_npdu::{NetworkMessageType, RejectMessageReason};
use bacnet_transport::port::TransportProvenance;
use bacnet_types::enums::ConfirmedServiceChoice;
use bytes::Bytes;

#[test]
fn conservative_and_configured_npdu_envelopes_use_forwarded_source() {
    let header = forwarded_npci_len(6, 6).unwrap();
    assert_eq!(header, 21);
    assert_eq!(DEFAULT_ROUTED_PATH_MAX_NPDU - header, 207);
    assert_eq!(1497 - header, 1476);
    assert_eq!(forwarded_npci_len(1, 1).unwrap(), 11);
    assert_eq!(forwarded_npci_len(4, 6).unwrap(), 19);
}

#[test]
fn forwarded_npci_rejects_unrepresentable_addresses() {
    assert!(forwarded_npci_len(256, 6).is_err());
    assert!(forwarded_npci_len(6, 0).is_err());
    assert!(forwarded_npci_len(6, 256).is_err());
}

/// A routed confirmed destination names one station on one remote network
/// (#1278): DNET 1 and 65534 pass, DNET 0 and 65535 fail, and so does a DADR
/// that is empty or too long, in the shared check and the forwarded NPCI.
#[test]
fn routed_unicast_needs_one_remote_network_and_one_station() {
    for dnet in [1, u16::MAX - 1] {
        assert!(check_routed_unicast(dnet, 1).is_ok());
    }
    for (dnet, dadr_len) in [(0, 6), (u16::MAX, 6), (100, 0), (100, 19)] {
        assert!(matches!(
            check_routed_unicast(dnet, dadr_len),
            Err(Error::InvalidArgument(_))
        ));
    }
    assert!(matches!(forwarded_npci_len(0, 6),
        Err(Error::InvalidArgument(m)) if m.to_string() == "routed destination MAC address must contain 1..=18 octets"));
}

/// Every MAC a routed path carries holds to [`MAX_MAC_LEN`](bacnet_npdu::MAX_MAC_LEN)
/// (#1267). An 18-octet router MAC, forwarded source and DADR build a path; one
/// octet more is refused, and a refused router MAC reserves no path entry.
#[tokio::test]
async fn routed_path_macs_hold_to_the_npdu_address_bound() {
    let longest = bacnet_npdu::MAX_MAC_LEN;
    assert_eq!(forwarded_npci_len(longest, longest).unwrap(), 45);
    assert!(matches!(forwarded_npci_len(6, longest + 1),
        Err(Error::InvalidConfig(m)) if m.to_string() == "local source MAC address for routed forwarding must contain 1..=18 octets"));
    assert!(matches!(forwarded_npci_len(longest + 1, 6),
        Err(Error::InvalidArgument(m)) if m.to_string() == "routed destination MAC address must contain 1..=18 octets"));

    let limits = Arc::new(RoutedPathLimits::with_capacity(
        4,
        Duration::from_millis(10),
        1,
    ));
    assert!(matches!(limits.acquire(&[2; 19], 100).await,
        Err(Error::InvalidArgument(m)) if m.to_string() == "immediate router MAC address must contain 1..=18 octets"));
    assert!(limits.state().entries.is_empty());
    drop(limits.acquire(&[2; 18], 100).await.unwrap());
    assert_eq!(limits.state().entries.len(), 1);
}

#[tokio::test]
async fn claimed_control_cannot_complete_reused_invoke_id_for_new_owner() {
    let limits = Arc::new(RoutedPathLimits::with_capacity(
        4,
        Duration::from_millis(10),
        1,
    ));
    let router = [2];
    let dadr = [3];
    let target = ConfirmedTarget::Routed {
        router_mac: &router,
        dest_network: 100,
        dest_mac: &dadr,
        one_station: false,
    };
    let _lease = limits.acquire(&router, 100).await.unwrap();
    let tsm_mac = target.transaction_peer().tsm_mac;
    let (mut tsm, _coordinator) = coordinated_tsm();
    let old = register_on(
        &mut tsm,
        &tsm_mac,
        target.transaction_peer().canonical,
        7,
        ConfirmedServiceChoice::READ_PROPERTY,
        false,
    );
    limits.install_active(target, &tsm_mac, 7, old.owner.clone(), 11, 0);
    assert!(limits.authorize_attempt(target, &tsm_mac, 7, &old.owner, 300));
    let (claimed, _, _) = limits.claim_active(&router, 100, 1).unwrap();

    assert!(tsm.cancel_transaction_for_owner(&tsm_mac, 7, &old.owner));
    let replacement = register_on(
        &mut tsm,
        &tsm_mac,
        target.transaction_peer().canonical,
        7,
        ConfirmedServiceChoice::READ_PROPERTY,
        false,
    );
    assert_eq!(
        tsm.complete_network_refusal_for_owner(
            &claimed.tsm_mac,
            claimed.invoke_id,
            &claimed.owner,
            TsmResponse::Failed(Box::new(Error::RoutedPathTooLong { dnet: 100 })),
        ),
        CompletionOutcome::NoTransaction
    );
    assert!(tsm.owner_is_current(&tsm_mac, 7, &replacement.owner));
    assert_eq!(tsm.pending_count(), 1);
}

/// A learned limit is never below the conservative one, whatever size is
/// committed (#2665): the claim path drops such rejects, and the commit
/// holds the floor on its own.
#[tokio::test]
async fn a_learned_limit_is_never_below_the_conservative_floor() {
    let limits = Arc::new(RoutedPathLimits::with_capacity(
        2,
        Duration::from_millis(10),
        1,
    ));
    let router = [2];
    let target = ConfirmedTarget::Routed {
        router_mac: &router,
        dest_network: 100,
        dest_mac: &[3],
        one_station: false,
    };
    let lease = limits.acquire(&router, 100).await.unwrap();
    let tsm_mac = target.transaction_peer().tsm_mac;
    let (mut tsm, _coordinator) = coordinated_tsm();
    let registration = register_on(
        &mut tsm,
        &tsm_mac,
        target.transaction_peer().canonical,
        9,
        ConfirmedServiceChoice::READ_PROPERTY,
        false,
    );
    let active = ActiveRoutedSend {
        path: RoutedPathKey::new(&router, 100),
        tsm_mac,
        invoke_id: 9,
        owner: registration.owner,
        forwarded_npci_len: 11,
        ingress_floor: 0,
    };
    let changed = limits.state().entries[&RoutedPathKey::new(&router, 100)].changed;
    limits.commit_learned_limit(active, 16, changed);
    assert_eq!(
        lease.open(&[0xFF, b'R'], 11),
        DEFAULT_ROUTED_PATH_MAX_NPDU - 11
    );
}

/// A change of the path's limit may run between a reason 4's claim and its
/// commit; a clear may even leave the entry to be reclaimed for another
/// path once the request drops its lease (#2667). The commit then learns
/// nothing and does not panic: the change reset learned evidence, and the
/// reject was for a frame sized before it.
#[tokio::test]
async fn a_commit_after_a_change_or_a_reclaim_learns_nothing() {
    let limits = Arc::new(RoutedPathLimits::with_capacity(
        1,
        Duration::from_millis(10),
        1,
    ));
    let router = [2];
    let key = RoutedPathKey::new(&router, 100);
    let target = ConfirmedTarget::Routed {
        router_mac: &router,
        dest_network: 100,
        dest_mac: &[3],
        one_station: false,
    };
    let tsm_mac = target.transaction_peer().tsm_mac;
    let (mut tsm, _coordinator) = coordinated_tsm();
    let mut active = |invoke_id| ActiveRoutedSend {
        path: key.clone(),
        tsm_mac: tsm_mac.clone(),
        invoke_id,
        owner: register_on(
            &mut tsm,
            &tsm_mac,
            target.transaction_peer().canonical,
            invoke_id,
            ConfirmedServiceChoice::READ_PROPERTY,
            false,
        )
        .owner,
        forwarded_npci_len: 11,
        ingress_floor: 0,
    };
    let learned = |limits: &RoutedPathLimits| {
        limits.state().entries.get(&key).and_then(|entry| {
            entry
                .learned
                .as_ref()
                .map(|learned| learned.exclusive_max_npdu)
        })
    };

    limits.configure(&router, 100, 1497).unwrap();
    let changed = limits.state().entries[&key].changed;
    // Nothing changed since the claim: it learns.
    limits.commit_learned_limit(active(1), 400, changed);
    assert_eq!(learned(&limits), Some(400));

    // A configure ran between the claim and the commit.
    let changed = limits.state().entries[&key].changed;
    limits.configure(&router, 100, 1497).unwrap();
    limits.commit_learned_limit(active(2), 300, changed);
    assert_eq!(learned(&limits), None);

    // A clear, and another path took the table's one entry.
    let changed = limits.state().entries[&key].changed;
    limits.clear(&router, 100).unwrap();
    drop(limits.acquire(&[9], 7).await.unwrap());
    assert!(!limits.state().entries.contains_key(&key));
    limits.commit_learned_limit(active(3), 300, changed);
    assert!(!limits.state().entries.contains_key(&key));
}

#[tokio::test]
async fn hostile_pre_tsm_paths_reclaim_idle_entries_at_capacity() {
    let limits = Arc::new(RoutedPathLimits::with_capacity(
        3,
        Duration::from_millis(10),
        1,
    ));
    for path in 1..=40u16 {
        let lease = limits.acquire(&path.to_be_bytes(), path).await.unwrap();
        // 228 NPDU - (9 + two 18-octet addresses) = 183 APDU.
        assert_eq!(
            lease.open(&[0xFF, b'R'], forwarded_npci_len(18, 18).unwrap()),
            183
        );
        drop(lease);
        assert!(limits.state().entries.len() <= 3);
    }
    assert_eq!(limits.state().entries.len(), 3);
}

#[tokio::test]
async fn configured_and_learned_evidence_are_never_evicted_for_capacity() {
    let limits = Arc::new(RoutedPathLimits::with_capacity(
        2,
        Duration::from_millis(10),
        1,
    ));
    let configured_key = RoutedPathKey::new(&[1], 100);
    let learned_key = RoutedPathKey::new(&[2], 200);

    limits.configure(&[1], 100, 1497).unwrap();

    let learned = limits.acquire(&[2], 200).await.unwrap();
    limits
        .state()
        .entries
        .get_mut(&learned_key)
        .unwrap()
        .learned = Some(LearnedPathLimit {
        exclusive_max_npdu: 300,
        observed_at: StdInstant::now(),
    });
    drop(learned);

    assert!(matches!(
        limits.acquire(&[3], 300).await,
        Err(Error::RoutedPathCapacityExceeded { capacity: 2 })
    ));
    let state = limits.state();
    assert_eq!(state.entries.len(), 2);
    assert_eq!(
        state.entries[&configured_key]
            .configured
            .as_ref()
            .unwrap()
            .max_npdu,
        1497
    );
    assert_eq!(
        state.entries[&learned_key]
            .learned
            .as_ref()
            .unwrap()
            .exclusive_max_npdu,
        300
    );
}

/// A full table keeps the entry of a path whose ended request may still
/// draw a refusal until its window is over: forgotten sooner, a refusal for
/// it would pass for the next request's own. It then goes like any idle
/// path's.
#[tokio::test(start_paused = true)]
async fn an_ended_requests_frames_keep_their_path_in_a_full_table_for_the_window() {
    let limits = Arc::new(RoutedPathLimits::with_capacity(
        1,
        Duration::from_millis(10),
        4,
    ));
    let router = [2];
    let target = ConfirmedTarget::Routed {
        router_mac: &router,
        dest_network: 100,
        dest_mac: &[3],
        one_station: false,
    };
    let tsm_mac = target.transaction_peer().tsm_mac;
    let (mut tsm, _coordinator) = coordinated_tsm();
    let registration = register_on(
        &mut tsm,
        &tsm_mac,
        target.transaction_peer().canonical,
        7,
        ConfirmedServiceChoice::READ_PROPERTY,
        false,
    );
    let lease = limits.acquire(&router, 100).await.unwrap();
    limits.install_active(target, &tsm_mac, 7, registration.owner.clone(), 11, 0);
    assert!(limits.authorize_attempt(target, &tsm_mac, 7, &registration.owner, 20));
    drop(lease);

    // The path itself is free at once.
    drop(limits.acquire(&router, 100).await.unwrap());
    tokio::time::sleep(Duration::from_millis(39)).await;
    assert!(matches!(
        limits.acquire(&[9], 7).await,
        Err(Error::RoutedPathCapacityExceeded { capacity: 1 })
    ));
    tokio::time::sleep(Duration::from_millis(1)).await;
    drop(limits.acquire(&[9], 7).await.unwrap());
}

#[tokio::test]
async fn capacity_cleanup_never_splits_a_held_or_waiting_same_path_gate() {
    let limits = Arc::new(RoutedPathLimits::with_capacity(
        2,
        Duration::from_millis(10),
        1,
    ));
    let held = limits.acquire(&[1], 100).await.unwrap();
    drop(limits.acquire(&[2], 200).await.unwrap());

    let waiter_limits = Arc::clone(&limits);
    let (acquired_tx, mut acquired_rx) = tokio::sync::mpsc::unbounded_channel();
    let waiter = tokio::spawn(async move {
        let _lease = waiter_limits.acquire(&[1], 100).await.unwrap();
        acquired_tx.send(()).unwrap();
    });
    tokio::task::yield_now().await;

    let replacement = limits.acquire(&[3], 300).await.unwrap();
    {
        let state = limits.state();
        assert!(state.entries.contains_key(&RoutedPathKey::new(&[1], 100)));
        assert!(!state.entries.contains_key(&RoutedPathKey::new(&[2], 200)));
    }
    assert!(acquired_rx.try_recv().is_err());

    drop(replacement);
    drop(held);
    tokio::time::timeout(Duration::from_millis(100), acquired_rx.recv())
        .await
        .expect("same-path waiter remained blocked")
        .expect("same-path waiter exited without acquiring the original gate");
    waiter.await.unwrap();
}

fn reason_4_control(router: &[u8], dnet: u16, ingress_sequence: u64) -> ReceivedNetworkControl {
    ReceivedNetworkControl {
        npdu: Npdu {
            message_type: Some(NetworkMessageType::REJECT_MESSAGE_TO_NETWORK),
            payload: Bytes::from(vec![
                RejectMessageReason::MESSAGE_TOO_LONG.to_raw(),
                (dnet >> 8) as u8,
                dnet as u8,
            ]),
            ..Npdu::default()
        },
        source_mac: MacAddr::from_slice(router),
        link_layer_group: false,
        data_attributes: Vec::new(),
        provenance: TransportProvenance::unverified(),
        ingress_sequence,
    }
}

#[tokio::test]
async fn control_queued_before_activation_cannot_claim_the_new_generation() {
    let limits = Arc::new(RoutedPathLimits::with_capacity(
        2,
        Duration::from_millis(10),
        1,
    ));
    let router = [2];
    let dadr = [3];
    let target = ConfirmedTarget::Routed {
        router_mac: &router,
        dest_network: 100,
        dest_mac: &dadr,
        one_station: false,
    };
    let lease = limits.acquire(&router, 100).await.unwrap();
    let tsm_mac = target.transaction_peer().tsm_mac;
    let (mut tsm, _coordinator) = coordinated_tsm();
    let mut registration = register_on(
        &mut tsm,
        &tsm_mac,
        target.transaction_peer().canonical,
        9,
        ConfirmedServiceChoice::READ_PROPERTY,
        false,
    );
    let tsm = Arc::new(SyncMutex::new(tsm));
    limits.install_active(target, &tsm_mac, 9, registration.owner.clone(), 11, 5);
    assert!(limits.authorize_attempt(target, &tsm_mac, 9, &registration.owner, 300));

    limits
        .handle_network_control(&tsm, reason_4_control(&router, 100, 5), None)
        .await;
    assert!(
        tsm.lock()
            .owner_is_current(&tsm_mac, 9, &registration.owner)
    );
    assert!(registration.response.try_recv().is_err());

    limits
        .handle_network_control(&tsm, reason_4_control(&router, 100, 6), None)
        .await;
    let TsmResponse::Failed(error) = registration.response.await.unwrap() else {
        panic!("expected the router's refusal")
    };
    assert!(matches!(*error, Error::RoutedPathTooLong { dnet: 100 }));
    drop(lease);
}
