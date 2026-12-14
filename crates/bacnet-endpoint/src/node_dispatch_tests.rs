use super::*;
use bacnet_encoding::apdu::{SimpleAck, encode_apdu};
use bacnet_endpoint_core::coordinator::{CanonicalPeer, LeaseMetadata, TerminalPolicy};
use bacnet_transport::port::TransportProvenance;
use bacnet_types::enums::ConfirmedServiceChoice;
use bytes::BytesMut;

fn envelope(invoke_id: u8) -> ReceivedApdu {
    let mut bytes = BytesMut::new();
    encode_apdu(
        &mut bytes,
        &Apdu::SimpleAck(SimpleAck {
            invoke_id,
            service_choice: ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
        }),
    )
    .unwrap();
    ReceivedApdu {
        router_response: None,
        direct_response: None,
        apdu: bytes.freeze(),
        source_mac: [2].into_iter().collect(),
        source_network: None,
        ingress_network: None,
        link_layer_group: false,
        is_group: false,
        global_broadcast: false,
        data_attributes: Vec::new(),
        provenance: TransportProvenance::unverified(),
        reply_tx: None,
    }
}

fn fixture() -> (
    DispatchParts,
    mpsc::Sender<ReceivedApdu>,
    mpsc::Sender<ReceivedApdu>,
    mpsc::Sender<PolicyOutcome>,
) {
    let (inbound_tx, inbound) = mpsc::channel(8);
    let (terminal_tx, terminal) = mpsc::channel(8);
    let (policy_tx, policy) = mpsc::channel(8);
    let coordinator = Arc::new(OutboundTransactionCoordinator::new());
    let shared = Arc::new(SessionShared {
        counters: std::sync::Mutex::new(PolicyCounters {
            ingress_policy: 0,
            no_server_role: 0,
            no_client_role: 0,
            unclaimed_terminal: 0,
        }),
    });
    (
        DispatchParts {
            inbound,
            terminal,
            policy,
            coordinator,
            shared,
            local_network: LocalNetworkNumber::default(),
        },
        inbound_tx,
        terminal_tx,
        policy_tx,
    )
}

/// A policy outcome for the policy queue.
fn outcome() -> PolicyOutcome {
    PolicyOutcome {
        reason: PolicyReason::MalformedApdu,
        received: envelope(99),
    }
}

/// With the request and policy queues refilled before every selection, an
/// answer in the answer queue is still taken within three selections, and
/// it releases its exact lease.
#[tokio::test]
async fn replenished_ingress_cannot_starve_a_valid_terminal() {
    let (mut parts, inbound, terminal, policy) = fixture();
    let lease = parts
        .coordinator
        .reserve(LeaseMetadata::requester(
            CanonicalPeer::direct(&[2]),
            ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
            TerminalPolicy::EitherAck,
        ))
        .unwrap();
    terminal.try_send(envelope(lease.invoke_id())).unwrap();
    let mut next = 0;
    let mut seen = [false; 3];
    for _ in 0..3 {
        if parts.inbound.is_empty() {
            inbound.try_send(envelope(99)).unwrap();
        }
        if parts.policy.is_empty() {
            policy.try_send(outcome()).unwrap();
        }
        match next_event(&mut parts, &mut next).await {
            DispatchEvent::Inbound(received) => {
                seen[0] = true;
                handle_inbound(&parts.shared, received);
            }
            DispatchEvent::Terminal(received) => {
                seen[1] = true;
                handle_terminal(&mut parts, received);
            }
            DispatchEvent::Policy(outcome) => {
                seen[2] = true;
                handle_ingress_policy(&parts.shared, outcome);
            }
            DispatchEvent::Closed => panic!("open streams"),
        }
    }
    assert_eq!(
        seen, [true; 3],
        "each ready stream must progress within three selections"
    );
    assert_eq!(
        parts.coordinator.active_count().unwrap(),
        0,
        "a valid terminal must release its exact lease"
    );
    let counters = parts.shared.counters();
    assert_eq!(counters.no_server_role, 1);
    assert_eq!(counters.ingress_policy, 1);
    assert_eq!(counters.no_client_role, 1);
}

#[tokio::test]
async fn cancellation_precedes_all_ready_dispatch_streams() {
    let (parts, inbound, terminal, policy) = fixture();
    let shared = Arc::clone(&parts.shared);
    inbound.try_send(envelope(99)).unwrap();
    terminal.try_send(envelope(99)).unwrap();
    policy.try_send(outcome()).unwrap();
    let (cancel, cancelled) = oneshot::channel();
    cancel.send(()).unwrap();
    assert!(matches!(
        dispatch_loop(parts, cancelled).await,
        SessionExit::Cancelled
    ));
    {
        let counters = shared.counters();
        assert_eq!(counters.no_server_role, 0);
        assert_eq!(counters.ingress_policy, 0);
        assert_eq!(counters.unclaimed_terminal, 0);
    }
}

#[tokio::test]
async fn closed_streams_drain_buffered_events_before_exit() {
    let (mut parts, inbound, terminal, policy) = fixture();
    inbound.try_send(envelope(99)).unwrap();
    terminal.try_send(envelope(99)).unwrap();
    policy.try_send(outcome()).unwrap();
    drop((inbound, terminal, policy));
    let mut next = 0;
    assert!(matches!(
        next_event(&mut parts, &mut next).await,
        DispatchEvent::Inbound(_)
    ));
    assert!(matches!(
        next_event(&mut parts, &mut next).await,
        DispatchEvent::Terminal(_)
    ));
    assert!(matches!(
        next_event(&mut parts, &mut next).await,
        DispatchEvent::Policy(_)
    ));
    assert!(matches!(
        next_event(&mut parts, &mut next).await,
        DispatchEvent::Closed
    ));
}

/// An answer the session's own queue gets for a lease nothing here can take
/// is released and counted: a client's lease, whose client has gone, and a
/// notification's, whose server's seat has gone.
#[tokio::test]
async fn an_answer_with_no_role_to_take_it_releases_its_lease_and_is_counted() {
    let (mut parts, _inbound, _terminal, _policy) = fixture();
    let peer = || CanonicalPeer::direct(&[2]);
    let notice = ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION;
    let no_client_role = |parts: &DispatchParts| {
        let counters = parts.shared.counters();
        (counters.no_client_role, counters.unclaimed_terminal)
    };

    // A client's lease.
    let lease = parts
        .coordinator
        .reserve(LeaseMetadata::requester(
            peer(),
            notice,
            TerminalPolicy::EitherAck,
        ))
        .unwrap();
    handle_terminal(&mut parts, envelope(lease.invoke_id()));
    assert_eq!(parts.coordinator.active_count().unwrap(), 0);
    assert_eq!(no_client_role(&parts), (1, 0));

    // A notification's lease.
    let lease = parts
        .coordinator
        .reserve(LeaseMetadata::notification(peer(), notice))
        .unwrap();
    handle_terminal(&mut parts, envelope(lease.invoke_id()));
    assert_eq!(parts.coordinator.active_count().unwrap(), 0);
    assert_eq!(no_client_role(&parts), (2, 0));

    // With no lease at all the answer is unclaimed, and nothing else.
    handle_terminal(&mut parts, envelope(7));
    assert_eq!(no_client_role(&parts), (2, 1));
}
