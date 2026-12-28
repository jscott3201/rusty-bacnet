//! A segment that names another service than its transfer's first (#3257):
//! the transfer ends with one Abort, neither notification is published, and
//! the invoke ID is free again.
use super::*;

/// The rest of a COV notification, under the other form's service choice:
/// joined, the two would make a whole notification.
#[tokio::test(start_paused = true)]
async fn a_segment_of_another_service_ends_the_transfer_and_nothing_is_published() {
    let mut lab = lab(true).await;
    let mut events = lab.client.cov_notifications();
    let body = cov_body(70);
    let half = body.len().div_ceil(2);
    let parts = segments(40, COV, &body, half, 1);
    assert_eq!(parts.len(), 2);
    lab.from(&PEER, &parts[0]).await;
    segment_ack(lab.next(&PEER).await, 40, 0, false, 1);
    let changed = segment(40, COV_MULTIPLE, 1, 1, false, body.slice(half..));
    lab.from(&PEER, &changed).await;
    aborted(
        lab.next(&PEER).await,
        40,
        AbortReason::INVALID_APDU_IN_THIS_STATE,
    );
    lab.quiet().await;
    assert!(events.try_recv().is_err(), "neither form was published");
    assert_eq!(lab.transfers(), Some((0, 0)));

    // The rest of the first request finds no transfer; sent whole again
    // under the same invoke ID, it is published once.
    lab.from(&PEER, &parts[1]).await;
    aborted(
        lab.next(&PEER).await,
        40,
        AbortReason::INVALID_APDU_IN_THIS_STATE,
    );
    for (seq, part) in parts.iter().enumerate() {
        lab.from(&PEER, part).await;
        segment_ack(lab.next(&PEER).await, 40, seq as u8, false, 1);
    }
    simple_ack(lab.next(&PEER).await, 40, COV);
    let event = events.recv().await.unwrap();
    assert_eq!(event.subscriber_process_identifier(), 70);
    lab.quiet().await;
    assert!(events.try_recv().is_err(), "published once");
    lab.client.stop().await.unwrap();
}

/// A notifier that restarted midway and begins another request under the
/// same invoke ID: its segment zero draws the Abort, and its next try goes
/// through.
#[tokio::test(start_paused = true)]
async fn a_restarted_notifier_is_aborted_once_and_its_next_try_is_published() {
    let mut lab = lab(true).await;
    let mut events = lab.client.cov_notifications();
    lab.from(&PEER, &segments(41, COV, &cov_body(71), 8, 1)[0])
        .await;
    segment_ack(lab.next(&PEER).await, 41, 0, false, 1);

    let (request, body) = multiple_body(72, 3);
    let parts = segments(41, COV_MULTIPLE, &body, body.len().div_ceil(2), 1);
    lab.from(&PEER, &parts[0]).await;
    aborted(
        lab.next(&PEER).await,
        41,
        AbortReason::INVALID_APDU_IN_THIS_STATE,
    );
    for (seq, part) in parts.iter().enumerate() {
        lab.from(&PEER, part).await;
        segment_ack(lab.next(&PEER).await, 41, seq as u8, false, 1);
    }
    simple_ack(lab.next(&PEER).await, 41, COV_MULTIPLE);
    let CovEvent::Multiple(event) = events.recv().await.unwrap() else {
        panic!("expected the several-object form");
    };
    assert_eq!(event.notification, request);
    lab.quiet().await;
    assert!(events.try_recv().is_err(), "published once");
    lab.client.stop().await.unwrap();
}
