use super::test_support::{coordinated_tsm, register};
use super::*;
use bacnet_endpoint_core::coordinator::{
    CanonicalPeer, OutboundTransactionCoordinator, ReserveError,
};
use bacnet_types::{enums::RejectReason, error::RemoteError};
use tokio::time::{Duration, timeout};

/// The Complex-ACK a ReadProperty transaction completes with (#2721).
pub(super) fn read_ack() -> TsmResponse {
    TsmResponse::ComplexAck {
        service_data: Bytes::new(),
    }
}

/// A ReadProperty to `mac`, a direct peer, registered on a TSM of its own:
/// the TSM, its coordinator, the invoke ID and the registration.
pub(super) fn read_to(
    mac: &[u8],
    segmented: bool,
) -> (
    Tsm,
    Arc<OutboundTransactionCoordinator>,
    u8,
    TransactionRegistration,
) {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (invoke_id, registration) = register(
        &mut tsm,
        mac,
        CanonicalPeer::direct(mac),
        ConfirmedServiceChoice::READ_PROPERTY,
        segmented,
    );
    (tsm, coordinator, invoke_id, registration)
}

/// Register another ReadProperty to `mac` on `tsm`.
fn read(tsm: &mut Tsm, mac: &[u8]) -> (u8, TransactionRegistration) {
    register(
        tsm,
        mac,
        CanonicalPeer::direct(mac),
        ConfirmedServiceChoice::READ_PROPERTY,
        false,
    )
}

fn assert_initial_response_aborted(
    admission: SegmentedResponseAdmission,
    expected_wire_reason: AbortReason,
) {
    match admission {
        SegmentedResponseAdmission::InitialResponseAborted { wire_reason } => {
            assert_eq!(wire_reason, expected_wire_reason);
        }
        other => panic!("expected aborted initial response, got {other:?}"),
    }
}

#[test]
fn invoke_ids_are_leased_in_turn() {
    let mac = [127, 0, 0, 1, 0xBA, 0xC0];
    let (mut tsm, _coordinator, id1, _first) = read_to(&mac, false);
    let (id2, _second) = read(&mut tsm, &mac);
    assert_eq!(id1, 0);
    assert_eq!(id2, 1);
}

/// The coordinator's invoke IDs are the node's, not one destination's: a
/// second destination is leased the next ID, never one another destination
/// holds.
#[test]
fn invoke_ids_are_unique_across_destinations() {
    let mac_a = [10, 0, 0, 1, 0xBA, 0xC0];
    let mac_b = [10, 0, 0, 2, 0xBA, 0xC0];
    let (mut tsm, coordinator, id_a, _a) = read_to(&mac_a, false);
    let (id_b, _b) = read(&mut tsm, &mac_b);
    assert_eq!(id_a, 0);
    assert_eq!(id_b, 1);
    assert_eq!(coordinator.active_count().unwrap(), 2);
}

#[test]
fn invoke_ids_run_out_after_256() {
    let mac = [127, 0, 0, 1, 0xBA, 0xC0];
    let (mut tsm, _coordinator) = coordinated_tsm();
    let mut held = Vec::new();
    for i in 0..256 {
        let (invoke_id, registration) = read(&mut tsm, &mac);
        assert_eq!(invoke_id, i as u8);
        held.push(registration);
    }
    assert!(matches!(
        tsm.register_coordinated_transaction_with_progress(
            MacAddr::from_slice(&mac),
            CanonicalPeer::direct(&mac),
            ConfirmedServiceChoice::READ_PROPERTY,
            false,
        ),
        Err(coordinated::CoordinatedRegistrationError::Reserve(
            ReserveError::Exhausted
        ))
    ));
}

/// A transaction's end gives its ID back: the coordinator leases the next
/// one in turn, and the ID given back once its turn comes round again.
#[test]
fn an_ended_transaction_makes_its_id_available() {
    let mac = [127, 0, 0, 1, 0xBA, 0xC0];
    let (mut tsm, coordinator, id0, _first) = read_to(&mac, false);
    let (id1, _second) = read(&mut tsm, &mac);
    assert_eq!(id0, 0);
    assert_eq!(id1, 1);
    assert!(tsm.cancel_transaction(&mac, id0));
    let (id2, _third) = read(&mut tsm, &mac);
    assert_eq!(id2, 2);
    assert!(tsm.cancel_transaction(&mac, id1));
    assert!(tsm.cancel_transaction(&mac, id2));
    assert_eq!(coordinator.active_count().unwrap(), 0);
    let mut held = Vec::new();
    let id3 = loop {
        let (invoke_id, registration) = read(&mut tsm, &mac);
        held.push(registration);
        if invoke_id == 0 {
            break invoke_id;
        }
    };
    assert_eq!(id3, 0);
    assert_eq!(held.len(), 254, "IDs 3 to 255, then 0 again");
}

#[tokio::test]
async fn register_and_complete_transaction() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, false);
    let rx = registration.response;
    let response = TsmResponse::ComplexAck {
        service_data: Bytes::from_static(&[0xDE, 0xAD]),
    };
    let outcome = tsm.complete_transaction(
        &mac,
        invoke_id,
        Some(ConfirmedServiceChoice::READ_PROPERTY),
        response,
    );
    assert_eq!(outcome, CompletionOutcome::Delivered);
    match rx.await.unwrap() {
        TsmResponse::ComplexAck { service_data } => assert_eq!(service_data, vec![0xDE, 0xAD]),
        _ => panic!("Expected ComplexAck"),
    }
}

#[tokio::test]
async fn mismatched_service_choice_leaves_the_transaction_pending() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    let (mut tsm, coordinator, invoke_id, registration) = read_to(&mac, false);
    let rx = registration.response;
    let outcome = tsm.complete_transaction(
        &mac,
        invoke_id,
        Some(ConfirmedServiceChoice::WRITE_PROPERTY),
        TsmResponse::ComplexAck {
            service_data: Bytes::from_static(&[0xBA, 0xD0]),
        },
    );
    assert_eq!(
        outcome,
        CompletionOutcome::ServiceChoiceMismatch {
            expected: ConfirmedServiceChoice::READ_PROPERTY,
            observed: ConfirmedServiceChoice::WRITE_PROPERTY,
        }
    );
    assert_eq!(tsm.pending_count(), 1, "transaction must stay pending");
    assert_eq!(
        coordinator.active_count().unwrap(),
        1,
        "the invoke ID must not have been handed back for reuse"
    );
    let outcome = tsm.complete_transaction(
        &mac,
        invoke_id,
        Some(ConfirmedServiceChoice::READ_PROPERTY),
        TsmResponse::ComplexAck {
            service_data: Bytes::from_static(&[0xDE, 0xAD]),
        },
    );
    assert_eq!(outcome, CompletionOutcome::Delivered);
    match rx.await.unwrap() {
        TsmResponse::ComplexAck { service_data } => {
            assert_eq!(service_data.as_ref(), &[0xDE, 0xAD]);
        }
        other => panic!("expected ComplexAck, got {other:?}"),
    }
}

#[tokio::test]
async fn a_response_without_a_service_choice_completes_any_transaction() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, false);
    let rx = registration.response;
    let outcome = tsm.complete_transaction(
        &mac,
        invoke_id,
        None,
        TsmResponse::remote(RemoteError::Reject {
            reason: RejectReason::UNRECOGNIZED_SERVICE,
        }),
    );
    assert_eq!(outcome, CompletionOutcome::Delivered);
    assert!(matches!(
        rx.await.unwrap(),
        TsmResponse::Remote {
            error: RemoteError::Reject {
                reason: RejectReason::UNRECOGNIZED_SERVICE
            },
            ..
        }
    ));
}

#[tokio::test]
async fn segmented_request_rejects_premature_terminal_response_kinds() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);

    for response_kind in 0..3 {
        let (mut tsm, coordinator, invoke_id, registration) = read_to(&mac, true);
        assert!(
            matches!(
                tsm.admit_terminal_response(&mac, invoke_id, None),
                TerminalResponseAdmission::PrematureSegmentedRequestAborted
            ),
            "response kind {response_kind} must be phase-gated before service correlation"
        );
        assert!(matches!(
            registration.response.await.unwrap(),
            TsmResponse::Remote { error: RemoteError::Abort { reason }, .. }
                if reason == AbortReason::INVALID_APDU_IN_THIS_STATE
        ));
        assert_eq!(tsm.pending_count(), 0);
        assert_eq!(coordinator.active_count().unwrap(), 0);
    }
}

#[tokio::test]
async fn segmented_complex_ack_zero_is_rejected_until_all_segments_are_sent() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, true);

    assert!(matches!(
        tsm.admit_segmented_complex_ack(&mac, invoke_id, 0, true),
        SegmentedResponseAdmission::InitialResponseAborted {
            wire_reason: AbortReason::INVALID_APDU_IN_THIS_STATE
        }
    ));
    assert!(matches!(
        registration.response.await.unwrap(),
        TsmResponse::Remote { error: RemoteError::Abort { reason }, .. }
            if reason == AbortReason::INVALID_APDU_IN_THIS_STATE
    ));
    assert_eq!(tsm.pending_count(), 0);
}

#[tokio::test]
async fn awaiting_response_initial_segment_admission_matrix() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    for (sequence_number, accepted, expected_wire_reason) in [
        (1, true, AbortReason::INVALID_APDU_IN_THIS_STATE),
        (0, false, AbortReason::SEGMENTATION_NOT_SUPPORTED),
        (1, false, AbortReason::INVALID_APDU_IN_THIS_STATE),
    ] {
        let (mut tsm, coordinator, invoke_id, registration) = read_to(&mac, false);

        assert_initial_response_aborted(
            tsm.admit_segmented_complex_ack(&mac, invoke_id, sequence_number, accepted),
            expected_wire_reason,
        );
        assert!(matches!(
            registration.response.await.unwrap(),
            TsmResponse::Remote { error: RemoteError::Abort { reason }, .. }
                if reason == AbortReason::INVALID_APDU_IN_THIS_STATE
        ));
        assert_eq!(tsm.pending_count(), 0);
        assert_eq!(coordinator.active_count().unwrap(), 0);
    }
}

#[test]
fn segmented_response_continuations_do_not_repeat_initial_admission() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, false);

    assert!(matches!(
        tsm.admit_segmented_complex_ack(&mac, invoke_id, 0, true),
        SegmentedResponseAdmission::Active(ref owner) if owner.same_as(&registration.owner)
    ));
    tsm.begin_segmented_response(&mac, invoke_id, &registration.owner)
        .unwrap();
    for (sequence_number, accepted) in [(1, true), (2, false)] {
        assert!(matches!(
            tsm.admit_segmented_complex_ack_for_owner(
                &mac,
                invoke_id,
                sequence_number,
                accepted,
                &registration.owner,
            ),
            SegmentedResponseAdmission::Active(ref owner)
                if owner.same_as(&registration.owner)
        ));
    }
    assert_eq!(tsm.pending_count(), 1);
}

#[tokio::test]
async fn segmented_request_initial_segment_admission_matrix() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    for (sequence_number, accepted, expected_wire_reason) in [
        (0, true, AbortReason::INVALID_APDU_IN_THIS_STATE),
        (0, false, AbortReason::SEGMENTATION_NOT_SUPPORTED),
        (1, false, AbortReason::INVALID_APDU_IN_THIS_STATE),
    ] {
        let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, true);

        assert_initial_response_aborted(
            tsm.admit_segmented_complex_ack(&mac, invoke_id, sequence_number, accepted),
            expected_wire_reason,
        );
        assert!(matches!(
            registration.response.await.unwrap(),
            TsmResponse::Remote { error: RemoteError::Abort { reason }, .. }
                if reason == AbortReason::INVALID_APDU_IN_THIS_STATE
        ));
        assert_eq!(tsm.pending_count(), 0);
    }
}

#[tokio::test]
async fn sent_all_segments_still_applies_initial_segment_admission() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    for (sequence_number, accepted, expected_wire_reason) in [
        (0, false, AbortReason::SEGMENTATION_NOT_SUPPORTED),
        (1, false, AbortReason::INVALID_APDU_IN_THIS_STATE),
    ] {
        let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, true);
        let mut token = tsm
            .begin_final_segment_send(&mac, invoke_id, &registration.owner)
            .unwrap();
        assert!(tsm.mark_final_segment_issued(&mac, invoke_id, &registration.owner, &mut token));

        assert_initial_response_aborted(
            tsm.admit_segmented_complex_ack_for_owner(
                &mac,
                invoke_id,
                sequence_number,
                accepted,
                &registration.owner,
            ),
            expected_wire_reason,
        );
        assert!(matches!(
            registration.response.await.unwrap(),
            TsmResponse::Remote { error: RemoteError::Abort { reason }, .. }
                if reason == AbortReason::INVALID_APDU_IN_THIS_STATE
        ));
        assert_eq!(tsm.pending_count(), 0);
    }

    let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, true);
    let mut token = tsm
        .begin_final_segment_send(&mac, invoke_id, &registration.owner)
        .unwrap();
    assert!(tsm.mark_final_segment_issued(&mac, invoke_id, &registration.owner, &mut token));
    assert!(matches!(
        tsm.admit_segmented_complex_ack_for_owner(
            &mac,
            invoke_id,
            0,
            true,
            &registration.owner,
        ),
        SegmentedResponseAdmission::Active(ref owner) if owner.same_as(&registration.owner)
    ));
}

#[tokio::test]
async fn invalid_initial_segment_resolves_final_send_polling() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    for (sequence_number, accepted, expected_wire_reason) in [
        (0, false, AbortReason::SEGMENTATION_NOT_SUPPORTED),
        (1, true, AbortReason::INVALID_APDU_IN_THIS_STATE),
    ] {
        let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, true);
        let mut token = tsm
            .begin_final_segment_send(&mac, invoke_id, &registration.owner)
            .unwrap();
        let (deferred_owner, issue) = match tsm
            .admit_segmented_complex_ack(&mac, invoke_id, 0, true)
        {
            SegmentedResponseAdmission::FinalSegmentSendPolling { owner, issue } => (owner, issue),
            other => panic!("expected final-send deferral, got {other:?}"),
        };

        assert_initial_response_aborted(
            tsm.admit_segmented_complex_ack_for_owner(
                &mac,
                invoke_id,
                sequence_number,
                accepted,
                &deferred_owner,
            ),
            expected_wire_reason,
        );
        assert!(!tsm.mark_final_segment_issued(&mac, invoke_id, &registration.owner, &mut token));
        drop(token);
        timeout(Duration::from_millis(100), issue.wait_until_polled())
            .await
            .expect("final-send admission waiter remained blocked");
        assert!(matches!(
            registration.response.await.unwrap(),
            TsmResponse::Remote { error: RemoteError::Abort { reason }, .. }
                if reason == AbortReason::INVALID_APDU_IN_THIS_STATE
        ));
    }
}

#[tokio::test]
async fn reject_and_abort_are_valid_throughout_segmented_request() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);

    for error in [
        RemoteError::Reject {
            reason: RejectReason::INVALID_PARAMETER_DATA_TYPE,
        },
        RemoteError::Abort {
            reason: AbortReason::SEGMENTATION_NOT_SUPPORTED,
        },
    ] {
        let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, true);
        assert_eq!(
            tsm.complete_transaction(&mac, invoke_id, None, TsmResponse::remote(error)),
            CompletionOutcome::Delivered
        );
        assert!(matches!(
            registration.response.await.unwrap(),
            TsmResponse::Remote { error: got, detail: None } if got == error
        ));
        assert_eq!(tsm.pending_count(), 0);
    }
}

#[tokio::test]
async fn sent_all_segments_enables_response_correlation_before_final_ack() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, true);
    let mut token = tsm
        .begin_final_segment_send(&mac, invoke_id, &registration.owner)
        .unwrap();
    assert!(tsm.mark_final_segment_issued(&mac, invoke_id, &registration.owner, &mut token));

    assert_eq!(
        tsm.complete_transaction(
            &mac,
            invoke_id,
            Some(ConfirmedServiceChoice::WRITE_PROPERTY),
            TsmResponse::SimpleAck,
        ),
        CompletionOutcome::ServiceChoiceMismatch {
            expected: ConfirmedServiceChoice::READ_PROPERTY,
            observed: ConfirmedServiceChoice::WRITE_PROPERTY,
        }
    );
    assert_eq!(tsm.pending_count(), 1);
    assert_eq!(
        tsm.complete_transaction(
            &mac,
            invoke_id,
            Some(ConfirmedServiceChoice::READ_PROPERTY),
            read_ack(),
        ),
        CompletionOutcome::Delivered
    );
    assert!(matches!(
        registration.response.await.unwrap(),
        TsmResponse::ComplexAck { .. }
    ));
}

#[test]
fn final_segment_ack_preserves_owner_in_await_confirmation() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    let (mut tsm, _coordinator, invoke_id, registration) = read_to(&mac, true);
    assert!(matches!(
        tsm.segment_ack_phase(&mac, invoke_id),
        SegmentAckPhase::SegmentedRequest(ref owner) if owner.same_as(&registration.owner)
    ));
    let mut token = tsm
        .begin_final_segment_send(&mac, invoke_id, &registration.owner)
        .unwrap();
    assert!(tsm.mark_final_segment_issued(&mac, invoke_id, &registration.owner, &mut token));
    assert!(tsm.finish_segmented_request(&mac, invoke_id, &registration.owner));
    assert!(matches!(
        tsm.segment_ack_phase(&mac, invoke_id),
        SegmentAckPhase::Outstanding
    ));
    assert!(tsm.owner_is_current(&mac, invoke_id, &registration.owner));
}

#[tokio::test]
async fn complete_unknown_transaction_reports_no_transaction() {
    let (mut tsm, _coordinator) = coordinated_tsm();
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    let outcome = tsm.complete_transaction(
        &mac,
        42,
        Some(ConfirmedServiceChoice::READ_PROPERTY),
        TsmResponse::SimpleAck,
    );
    assert_eq!(outcome, CompletionOutcome::NoTransaction);
}

#[test]
fn cancel_transaction() {
    let mac = MacAddr::from_slice(&[127, 0, 0, 1, 0xBA, 0xC0]);
    let (mut tsm, coordinator, invoke_id, registration) = read_to(&mac, false);
    let _rx = registration.response;
    assert_eq!(tsm.pending_count(), 1);
    assert!(tsm.cancel_transaction(&mac, invoke_id));
    assert_eq!(tsm.pending_count(), 0);
    assert_eq!(coordinator.active_count().unwrap(), 0);
}
