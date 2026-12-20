//! A request a node's source audit diverts makes one record (#3149),
//! made by the caller's watch: the copy of the client that runs the
//! request makes none of its own, in the node's task or in the caller's.
use super::*;
use bacnet_client::client::ClientOptions;
use bacnet_client::client::outcome::{AbortedBy, AckKind, Origin, Outcome, Service, channel};
use bacnet_encoding::apdu::{AbortPdu, SimpleAck};
use bacnet_types::enums::AbortReason;

#[tokio::test(start_paused = true)]
async fn a_diverted_request_makes_one_record() {
    let mut endpoint = source(true).await;
    let (sink, mut records) = channel(8);
    let options = ClientOptions::default().with_request_records(Arc::new(sink));
    let client = Arc::new(endpoint.node.client_with(options).unwrap());

    // A read is the node's to audit, which runs it in a task of its own.
    let reader = Arc::clone(&client);
    let read = tokio::spawn(async move {
        let property = PropertyIdentifier::PRESENT_VALUE;
        reader
            .read_property(&direct_read(), analog(), property, None)
            .await
    });
    let (_, request) = endpoint.request().await;
    endpoint
        .deliver_apdu(ack(&request, 5), mac(PEER), None)
        .await;
    assert!(bounded_for(STEP, read).await.unwrap().is_ok());
    record(endpoint.next().await, SINK);
    let made = records.try_recv().expect("the read's record");
    assert!(records.try_recv().is_err(), "one record");
    assert_eq!(made.service, Service::Confirmed(request.service_choice));
    assert_eq!(made.origin, Origin::Caller);
    let complex = Outcome::Answered {
        ack: AckKind::Complex,
        segmented: false,
    };
    assert_eq!(made.outcome, complex);
    // Registered in the node's task: the invoke ID comes back, and what
    // the caller's task cannot see reads as nothing.
    assert_eq!(made.invoke_id, Some(request.invoke_id));
    assert_eq!((made.round_trip, made.retries), (None, 0));
    assert!(!made.request_segmented);

    // A subscription is not audited: diverted all the same, it runs in
    // its caller's task, under the caller's watch.
    let subscriber = Arc::clone(&client);
    let subscribe = tokio::spawn(async move {
        subscriber
            .subscribe_cov(&direct_read(), 1, analog(), false, Some(60))
            .await
    });
    let (_, request) = endpoint.request().await;
    let simple = Apdu::SimpleAck(SimpleAck {
        invoke_id: request.invoke_id,
        service_choice: request.service_choice,
    });
    endpoint.deliver_apdu(simple, mac(PEER), None).await;
    assert!(bounded_for(STEP, subscribe).await.unwrap().is_ok());
    let made = records.try_recv().expect("the subscription's record");
    assert!(records.try_recv().is_err(), "one record");
    assert_eq!(made.invoke_id, Some(request.invoke_id));
    let simple = Outcome::Answered {
        ack: AckKind::Simple,
        segmented: false,
    };
    assert_eq!(made.outcome, simple);
    assert!(made.round_trip.is_some());
    endpoint.stop().await;
}

/// A diverted request the node refuses as it shuts down, before the
/// request registered, is not sent: no invoke ID came back.
#[tokio::test(start_paused = true)]
async fn a_request_the_stopping_node_refuses_is_not_sent() {
    let mut endpoint = source(true).await;
    let (sink, mut records) = channel(8);
    let options = ClientOptions::default().with_request_records(Arc::new(sink));
    let client = endpoint.node.client_with(options).unwrap();
    bacnet_server::test_support::close_notifications(pool(&endpoint.node));
    let property = PropertyIdentifier::PRESENT_VALUE;
    let station = direct_read();
    let read = client.read_property(&station, analog(), property, None);
    let refused = bounded_for(STEP, read).await;
    let closed = bacnet_types::error::Lifecycle::Closed;
    assert!(
        matches!(&refused, Err(Error::State(state, _)) if *state == closed),
        "{refused:?}"
    );
    let made = records.try_recv().expect("the read's record");
    assert!(records.try_recv().is_err(), "one record");
    assert_eq!((made.outcome, made.invoke_id), (Outcome::NotSent, None));
    assert!(endpoint.sent.try_recv().is_err(), "nothing was sent");
    drop(client);
    endpoint.stop().await;
}

/// A device's Abort of a request the node ran in a task of its own: the
/// caller's record cannot see which side aborted and does not guess, and
/// an abort with the reason the client's own timeout uses stays an abort.
#[tokio::test(start_paused = true)]
async fn an_abort_of_a_node_run_request_names_no_side() {
    let mut endpoint = source(true).await;
    let (sink, mut records) = channel(8);
    let options = ClientOptions::default().with_request_records(Arc::new(sink));
    let client = Arc::new(endpoint.node.client_with(options).unwrap());
    for reason in [AbortReason::BUFFER_OVERFLOW, AbortReason::TSM_TIMEOUT] {
        let reader = Arc::clone(&client);
        let read = tokio::spawn(async move {
            let property = PropertyIdentifier::PRESENT_VALUE;
            reader
                .read_property(&direct_read(), analog(), property, None)
                .await
        });
        let (_, request) = endpoint.request().await;
        let abort = Apdu::Abort(AbortPdu {
            sent_by_server: true,
            invoke_id: request.invoke_id,
            abort_reason: reason,
        });
        endpoint.deliver_apdu(abort, mac(PEER), None).await;
        assert!(bounded_for(STEP, read).await.unwrap().is_err());
        record(endpoint.next().await, SINK);
        let made = records.try_recv().expect("the read's record");
        assert!(records.try_recv().is_err(), "one record");
        let by = AbortedBy::Unknown;
        assert_eq!(made.outcome, Outcome::Abort { reason, by });
        assert_eq!(made.invoke_id, Some(request.invoke_id));
    }
    drop(client);
    endpoint.stop().await;
}
