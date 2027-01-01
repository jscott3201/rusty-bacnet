//! One record per request, with the ending the request had (#3149): a
//! client on a test link, its device scripted frame by frame.

use std::sync::Arc;

use bacnet_encoding::apdu::{
    AbortPdu, Apdu, ComplexAck, ConfirmedRequest, ErrorPdu, RejectPdu, SegmentAck, SimpleAck,
    encode_apdu,
};
use bacnet_encoding::npdu::{Npdu, encode_npdu};
use bacnet_transport::port::{ReceivedNpdu, TransportProvenance};
use bacnet_transport::test_transport::{StartMode, TestTransport, TestTransportHandle};
use bacnet_types::MacAddr;
use bacnet_types::enums::{
    AbortReason, ConfirmedServiceChoice, EnableDisable, ErrorClass, ErrorCode, ObjectType,
    ReinitializedState, RejectReason, Segmentation, UnconfirmedServiceChoice,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc;
use tokio::time::{Duration, timeout};

use super::*;
use crate::client::{
    BACnetClient, Broadcast, ClientConfig, ClientOptions, ManagedCovSubscriptionOptions,
    RequestSettings,
};

const CLIENT_MAC: &[u8] = &[0x01];
const DEVICE_MAC: &[u8] = &[0x02];
const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;
const WRITE: ConfirmedServiceChoice = ConfirmedServiceChoice::WRITE_PROPERTY;

type Client = Arc<BACnetClient<TestTransport>>;

struct Lab {
    client: Client,
    link: TestTransportHandle,
    records: mpsc::Receiver<RequestRecord>,
    sink: ChannelSink,
}

/// A client whose records queue, `capacity` at most, on a link the test
/// answers by hand.
async fn lab_with(config: ClientConfig, capacity: usize) -> Lab {
    let transport = TestTransport::builder()
        .local_mac(CLIENT_MAC)
        .start(StartMode::Fresh(64))
        .build();
    let link = transport.handle();
    let (sink, records) = channel(capacity);
    let options = ClientOptions::default().with_request_records(Arc::new(sink.clone()));
    let client = BACnetClient::start_with_options(config, transport, options)
        .await
        .unwrap();
    Lab {
        client: Arc::new(client),
        link,
        records,
        sink,
    }
}

/// One second to an answer, and `retries` retries.
fn config(retries: u8) -> ClientConfig {
    ClientConfig {
        requests: RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(1))
            .with_apdu_retries(retries),
        ..ClientConfig::default()
    }
}

async fn lab() -> Lab {
    lab_with(config(0), 16).await
}

impl Lab {
    /// Hand the client `apdu` from the device.
    async fn answer(&self, apdu: &Apdu) {
        let mut apdu_buf = BytesMut::new();
        encode_apdu(&mut apdu_buf, apdu).unwrap();
        let mut npdu_buf = BytesMut::new();
        let npdu = Npdu {
            payload: apdu_buf.freeze(),
            ..Npdu::default()
        };
        encode_npdu(&mut npdu_buf, &npdu).unwrap();
        let inbound = self.link.inbound().expect("the link is started");
        inbound
            .send(ReceivedNpdu {
                direct_response: None,
                npdu: npdu_buf.freeze(),
                source_mac: MacAddr::from_slice(DEVICE_MAC),
                link_layer_group: false,
                data_attributes: Vec::new(),
                provenance: TransportProvenance::unverified(),
                reply_tx: None,
            })
            .await
            .unwrap();
    }

    /// The `index`th frame the client sent, as the confirmed request it is.
    async fn request(&self, index: usize) -> ConfirmedRequest {
        let sent = self.link.sent();
        timeout(Duration::from_secs(600), sent.wait_for_len(index + 1))
            .await
            .unwrap_or_else(|_| panic!("frame {index} was never sent"));
        match sent.frame(index).apdu() {
            Apdu::ConfirmedRequest(request) => request,
            other => panic!("frame {index}: a ConfirmedRequest, not {other:?}"),
        }
    }

    /// Run `service` with `data` to the device, answered with what
    /// `answer` makes of its invoke ID; the call's result and its record.
    async fn exchange(
        &mut self,
        service: ConfirmedServiceChoice,
        data: &[u8],
        answer: impl FnOnce(u8) -> Apdu,
    ) -> (Result<Bytes, Error>, RequestRecord, u8) {
        let frames = self.link.sent().len();
        let client = Arc::clone(&self.client);
        let data = data.to_vec();
        let call =
            tokio::spawn(async move { client.confirmed_request(DEVICE_MAC, service, &data).await });
        let invoke_id = self.request(frames).await.invoke_id;
        self.answer(&answer(invoke_id)).await;
        let result = call.await.unwrap();
        (result, self.only_record(), invoke_id)
    }

    /// The one record made so far.
    fn only_record(&mut self) -> RequestRecord {
        let record = self.records.try_recv().expect("a record");
        assert!(self.records.try_recv().is_err(), "one record a request");
        record
    }
}

fn simple_ack(invoke_id: u8, service_choice: ConfirmedServiceChoice) -> Apdu {
    Apdu::SimpleAck(SimpleAck {
        invoke_id,
        service_choice,
    })
}

fn complex_ack(invoke_id: u8, service_choice: ConfirmedServiceChoice, data: &[u8]) -> Apdu {
    Apdu::ComplexAck(ComplexAck {
        segmented: false,
        more_follows: false,
        invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice,
        service_ack: Bytes::copy_from_slice(data),
    })
}

fn device() -> Destination {
    Destination::Station {
        network: 0,
        mac: MacAddr::from_slice(DEVICE_MAC),
        router: None,
    }
}

/// An acknowledged request's record: where it went, its service, the
/// invoke ID on the wire, the octets each way, and how long the answer
/// took. The Device instance is the discovery table's.
#[tokio::test(start_paused = true)]
async fn an_answered_request_makes_one_record() {
    let mut lab = lab().await;
    let frames = lab.link.sent().len();
    let client = Arc::clone(&lab.client);
    let began = tokio::time::Instant::now().into_std();
    let call =
        tokio::spawn(async move { client.confirmed_request(DEVICE_MAC, READ, &[1, 2, 3]).await });
    let invoke_id = lab.request(frames).await.invoke_id;
    tokio::time::sleep(Duration::from_millis(30)).await;
    lab.answer(&complex_ack(invoke_id, READ, &[9; 7])).await;
    assert_eq!(call.await.unwrap().unwrap().len(), 7);
    let record = lab.only_record();
    let RequestRecord {
        destination,
        device_instance,
        service,
        invoke_id: recorded,
        origin,
        request_data_octets,
        request_segmented,
        response_data_octets,
        retries,
        waited,
        round_trip,
        ended_at,
        outcome,
    } = record;
    // The end on the runtime's clock: the start is the end less the round
    // trip and the wait.
    assert_eq!(ended_at, began + Duration::from_millis(30));
    assert!(ended_at <= tokio::time::Instant::now().into_std());
    assert_eq!(ended_at - round_trip.unwrap() - waited, began);
    assert_eq!(destination, device());
    assert_eq!(device_instance, None, "no row in the table");
    assert_eq!(service, Service::Confirmed(READ));
    assert_eq!(recorded, Some(invoke_id));
    assert_eq!(origin, Origin::Caller);
    assert!(!origin.is_clients_own());
    assert_eq!((request_data_octets, response_data_octets), (3, 7));
    assert!(!request_segmented);
    assert_eq!(retries, 0);
    assert_eq!(waited, Duration::ZERO);
    assert_eq!(round_trip, Some(Duration::from_millis(30)));
    let complex = Outcome::Answered {
        ack: AckKind::Complex,
        segmented: false,
    };
    assert_eq!(outcome, complex);

    lab.client.add_device(4321, DEVICE_MAC).await.unwrap();
    let (result, record, _) = lab
        .exchange(WRITE, &[5; 12], |id| simple_ack(id, WRITE))
        .await;
    assert!(result.unwrap().is_empty());
    assert_eq!(record.device_instance, Some(4321));
    assert_eq!(
        (record.request_data_octets, record.response_data_octets),
        (12, 0)
    );
    let simple = Outcome::Answered {
        ack: AckKind::Simple,
        segmented: false,
    };
    assert_eq!(record.outcome, simple);
    assert_eq!(lab.sink.counters().delivered, 2);
}

/// An empty answer to a service that only takes a Complex-ACK is one, and
/// not a Simple-ACK because it carries no data.
#[tokio::test(start_paused = true)]
async fn an_empty_answer_to_a_complex_ack_service_is_recorded_as_complex() {
    let mut lab = lab().await;
    let (result, record, _) = lab
        .exchange(READ, &[1], |id| complex_ack(id, READ, &[]))
        .await;
    assert!(result.unwrap().is_empty());
    let complex = Outcome::Answered {
        ack: AckKind::Complex,
        segmented: false,
    };
    assert_eq!(record.outcome, complex);
}

/// An Error PDU, a Reject PDU and the device's Abort PDU each end the
/// request as what they are.
#[tokio::test(start_paused = true)]
async fn the_devices_refusals_are_recorded_as_they_came() {
    let mut lab = lab().await;
    let (result, record, invoke_id) = lab
        .exchange(READ, &[1], |invoke_id| {
            Apdu::Error(ErrorPdu {
                invoke_id,
                service_choice: READ,
                error_class: ErrorClass::PROPERTY,
                error_code: ErrorCode::UNKNOWN_PROPERTY,
                error_data: Bytes::new(),
            })
        })
        .await;
    assert!(result.is_err());
    let error = Outcome::Error {
        class: ErrorClass::PROPERTY,
        code: ErrorCode::UNKNOWN_PROPERTY,
    };
    assert_eq!(record.outcome, error);
    assert_eq!(record.invoke_id, Some(invoke_id));
    assert_eq!(record.response_data_octets, 0);

    let reason = RejectReason::UNRECOGNIZED_SERVICE;
    let (_, record, _) = lab
        .exchange(READ, &[1], |invoke_id| {
            Apdu::Reject(RejectPdu {
                invoke_id,
                reject_reason: reason,
            })
        })
        .await;
    assert_eq!(record.outcome, Outcome::Reject { reason });

    // The device's abort, with the reason the client's own timeout has.
    for reason in [AbortReason::BUFFER_OVERFLOW, AbortReason::TSM_TIMEOUT] {
        let (_, record, _) = lab
            .exchange(READ, &[1], |invoke_id| {
                Apdu::Abort(AbortPdu {
                    sent_by_server: true,
                    invoke_id,
                    abort_reason: reason,
                })
            })
            .await;
        let by = AbortedBy::Peer;
        assert_eq!(record.outcome, Outcome::Abort { reason, by });
    }
}

/// A request nothing answers times out after its retries, each counted.
#[tokio::test(start_paused = true)]
async fn a_timeout_is_recorded_with_its_retries() {
    let mut lab = lab_with(config(2), 16).await;
    let result = lab.client.confirmed_request(DEVICE_MAC, READ, &[1]).await;
    assert!(result.is_err());
    let record = lab.only_record();
    assert_eq!(record.outcome, Outcome::Timeout);
    assert_eq!(record.retries, 2);
    assert_eq!(record.round_trip, Some(Duration::from_secs(3)));
    assert_eq!(record.invoke_id, Some(lab.request(0).await.invoke_id));
}

/// A send the link refuses, and a request refused for its length before
/// it had an invoke ID, are both not sent.
#[tokio::test(start_paused = true)]
async fn a_request_that_never_left_is_not_sent() {
    let mut lab = lab().await;
    lab.link.fail_next_send();
    let result = lab.client.confirmed_request(DEVICE_MAC, READ, &[1]).await;
    assert!(result.is_err());
    let record = lab.only_record();
    assert_eq!(record.outcome, Outcome::NotSent);
    assert!(record.invoke_id.is_some(), "refused at the send");
    assert_eq!(record.retries, 0);

    // Below what any device accepts: refused where the request is sized.
    lab.link.set_egress_limit(40);
    let result = lab.client.confirmed_request(DEVICE_MAC, READ, &[1]).await;
    assert!(matches!(result, Err(Error::InvalidConfig(_))), "{result:?}");
    let record = lab.only_record();
    assert_eq!(record.outcome, Outcome::NotSent);
    assert_eq!((record.invoke_id, record.round_trip), (None, None));
    assert_eq!(record.destination, device());

    // No one station: refused where the request path checks its target.
    let nowhere: &[u8] = &[];
    let result = lab.client.confirmed_request(nowhere, READ, &[1]).await;
    assert!(result.is_err());
    let record = lab.only_record();
    assert_eq!((record.outcome, record.invoke_id), (Outcome::NotSent, None));
}

/// A request whose future is dropped is cancelled: the record is made at
/// the drop, with the invoke ID it had.
#[tokio::test(start_paused = true)]
async fn a_dropped_request_is_cancelled() {
    let mut lab = lab().await;
    {
        let request = lab.client.confirmed_request(DEVICE_MAC, READ, &[1]);
        tokio::pin!(request);
        let waited = timeout(Duration::from_millis(100), &mut request).await;
        assert!(waited.is_err(), "nothing answers");
        assert!(lab.records.try_recv().is_err(), "still open");
    }
    let record = lab.only_record();
    assert_eq!(record.outcome, Outcome::Cancelled);
    assert_eq!(record.invoke_id, Some(lab.request(0).await.invoke_id));
    assert_eq!(record.round_trip, Some(Duration::from_millis(100)));
}

/// A request future dropped while its thread unwinds from a panic makes
/// no record: the sink is not called inside the unwind.
#[tokio::test(start_paused = true)]
async fn a_request_dropped_by_a_panic_calls_no_sink() {
    let mut lab = lab().await;
    let mut request = Box::pin(lab.client.confirmed_request(DEVICE_MAC, READ, &[1]));
    let waited = timeout(Duration::from_millis(100), &mut request).await;
    assert!(waited.is_err(), "nothing answers");
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _held = request;
        panic!("a caller's panic, with its request in hand");
    }));
    assert!(unwound.is_err());
    assert!(lab.records.try_recv().is_err(), "no record from the unwind");
    assert_eq!(lab.sink.counters(), ChannelCounters::default());
}

/// A request that went out and ended with neither an answer nor a
/// timeout says what ended it: an acknowledgement of the wrong form, and
/// a link that failed the retry.
#[tokio::test(start_paused = true)]
async fn a_failure_names_its_cause() {
    let mut lab = lab_with(config(1), 16).await;
    let (result, record, invoke_id) = lab
        .exchange(READ, &[1], |invoke_id| simple_ack(invoke_id, READ))
        .await;
    assert!(
        matches!(result, Err(Error::UnexpectedAck { .. })),
        "{result:?}"
    );
    let cause = FailureCause::WrongAck;
    assert_eq!(record.outcome, Outcome::Failed { cause });
    assert_eq!(record.invoke_id, Some(invoke_id));

    // The first send leaves; the link refuses the retry.
    let frames = lab.link.sent().len();
    let client = Arc::clone(&lab.client);
    let call = tokio::spawn(async move { client.confirmed_request(DEVICE_MAC, READ, &[1]).await });
    lab.request(frames).await;
    lab.link.fail_next_send();
    let result = call.await.unwrap();
    assert!(matches!(result, Err(Error::Transport(_))), "{result:?}");
    let record = lab.only_record();
    let cause = FailureCause::Link;
    assert_eq!(record.outcome, Outcome::Failed { cause });
    assert_eq!(record.retries, 1);
}

/// A segmented request whose first segment the link refuses is not sent,
/// as an unsegmented one is not.
#[tokio::test(start_paused = true)]
async fn a_segmented_request_refused_at_its_first_segment_is_not_sent() {
    let segmented = ClientConfig {
        max_apdu_length: 50,
        proposed_window_size: 1,
        ..config(0)
    };
    let mut lab = lab_with(segmented, 16).await;
    lab.link.fail_next_send();
    let result = lab
        .client
        .confirmed_request(DEVICE_MAC, WRITE, &[7; 60])
        .await;
    assert!(result.is_err());
    let record = lab.only_record();
    assert_eq!(record.outcome, Outcome::NotSent);
    assert!(record.request_segmented);
    assert!(record.invoke_id.is_some(), "refused at the send");
}

/// A segmented request cut off while its first segment's send was under
/// way may have left: the record says it failed for the stop, not that it
/// was not sent.
#[tokio::test(start_paused = true)]
async fn a_first_segment_cut_off_in_its_send_is_not_called_unsent() {
    let segmented = ClientConfig {
        max_apdu_length: 50,
        proposed_window_size: 1,
        ..config(0)
    };
    let mut lab = lab_with(segmented, 16).await;
    lab.link.block_next_send();
    let client = Arc::clone(&lab.client);
    let call =
        tokio::spawn(async move { client.confirmed_request(DEVICE_MAC, WRITE, &[7; 60]).await });
    lab.link.wait_blocked().await;
    let stopper = Arc::clone(&lab.client);
    let stop = tokio::spawn(async move { stopper.stop().await });
    let result = timeout(Duration::from_secs(600), call)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(result, Err(Error::RequestCutOff { sent: true })),
        "{result:?}"
    );
    let record = lab.only_record();
    let cause = FailureCause::Stopped;
    assert_eq!(record.outcome, Outcome::Failed { cause });
    assert!(record.request_segmented);
    lab.link.release_sends(1);
    let _ = stop.await;
}

/// An acknowledgement that comes in segments is recorded as segmented,
/// with its reassembled length.
#[tokio::test(start_paused = true)]
async fn a_segmented_answer_is_recorded_as_one() {
    let mut lab = lab().await;
    let client = Arc::clone(&lab.client);
    let call = tokio::spawn(async move { client.confirmed_request(DEVICE_MAC, READ, &[1]).await });
    let invoke_id = lab.request(0).await.invoke_id;
    for (sequence, more_follows) in [(0, true), (1, false)] {
        let segment = Apdu::ComplexAck(ComplexAck {
            segmented: true,
            more_follows,
            invoke_id,
            sequence_number: Some(sequence),
            proposed_window_size: Some(1),
            service_choice: READ,
            service_ack: Bytes::from(vec![sequence; 20]),
        });
        lab.answer(&segment).await;
        // The client's SegmentACK for it.
        let sent = lab.link.sent();
        let frames = 2 + usize::from(sequence);
        timeout(Duration::from_secs(600), sent.wait_for_len(frames))
            .await
            .expect("a SegmentACK");
    }
    assert_eq!(call.await.unwrap().unwrap().len(), 40);
    let record = lab.only_record();
    let segmented = Outcome::Answered {
        ack: AckKind::Complex,
        segmented: true,
    };
    assert_eq!(record.outcome, segmented);
    assert_eq!(record.response_data_octets, 40);
    assert!(!record.request_segmented);
}

/// A request too long for one APDU is recorded as segmented; an abort of
/// the client's own making is the client's.
#[tokio::test(start_paused = true)]
async fn a_segmented_request_and_the_clients_own_abort() {
    let segmented = ClientConfig {
        max_apdu_length: 50,
        proposed_window_size: 1,
        ..config(0)
    };
    let mut lab = lab_with(segmented, 16).await;
    let client = Arc::clone(&lab.client);
    let call =
        tokio::spawn(async move { client.confirmed_request(DEVICE_MAC, WRITE, &[7; 60]).await });
    let invoke_id = lab.request(0).await.invoke_id;
    for sequence_number in 0..2 {
        lab.request(usize::from(sequence_number)).await;
        lab.answer(&Apdu::SegmentAck(SegmentAck {
            negative_ack: false,
            sent_by_server: true,
            invoke_id,
            sequence_number,
            actual_window_size: 1,
        }))
        .await;
    }
    lab.answer(&simple_ack(invoke_id, WRITE)).await;
    call.await.unwrap().unwrap();
    let record = lab.only_record();
    assert!(record.request_segmented);
    assert_eq!(record.request_data_octets, 60);
    assert_eq!(record.invoke_id, Some(invoke_id));
    let simple = Outcome::Answered {
        ack: AckKind::Simple,
        segmented: false,
    };
    assert_eq!(record.outcome, simple);

    // A client that takes no segments aborts a segmented answer itself.
    let unsegmented = ClientConfig {
        segmentation: Segmentation::NO_SEGMENTATION,
        ..config(0)
    };
    let mut lab = lab_with(unsegmented, 16).await;
    let (result, record, _) = lab
        .exchange(READ, &[1], |invoke_id| {
            Apdu::ComplexAck(ComplexAck {
                segmented: true,
                more_follows: true,
                invoke_id,
                sequence_number: Some(0),
                proposed_window_size: Some(1),
                service_choice: READ,
                service_ack: Bytes::from(vec![0; 20]),
            })
        })
        .await;
    assert!(result.is_err());
    let Outcome::Abort { by, .. } = record.outcome else {
        panic!("an abort, not {:?}", record.outcome);
    };
    assert_eq!(by, AbortedBy::Client);
}

/// An unconfirmed request makes its record when its send ends: a
/// broadcast says which kind, and a send the link refuses is not sent.
#[tokio::test(start_paused = true)]
async fn unconfirmed_requests_are_recorded_at_their_send() {
    let mut lab = lab().await;
    lab.client.who_is(Broadcast::Local, None).await.unwrap();
    let record = lab.only_record();
    assert_eq!(record.destination, Destination::LocalBroadcast);
    let who_is = Service::Unconfirmed(UnconfirmedServiceChoice::WHO_IS);
    assert_eq!(record.service, who_is);
    assert_eq!(record.outcome, Outcome::Sent);
    assert_eq!((record.invoke_id, record.round_trip), (None, None));

    lab.client.who_is(Broadcast::Global, None).await.unwrap();
    assert_eq!(lab.only_record().destination, Destination::GlobalBroadcast);
    lab.client
        .who_is(Broadcast::Network(7), None)
        .await
        .unwrap();
    let network = Destination::NetworkBroadcast { network: 7 };
    assert_eq!(lab.only_record().destination, network);

    let service = UnconfirmedServiceChoice::UNCONFIRMED_TEXT_MESSAGE;
    lab.link.fail_next_send();
    let sent = lab.client.unconfirmed_request(DEVICE_MAC, service, &[1, 2]);
    assert!(sent.await.is_err());
    let record = lab.only_record();
    assert_eq!(record.destination, device());
    assert_eq!(record.outcome, Outcome::NotSent);
    assert_eq!(record.request_data_octets, 2);
}

/// A managed COV subscription's first request is its caller's; each
/// renewal is the client's own.
#[tokio::test(start_paused = true)]
async fn a_cov_renewal_is_the_clients_own() {
    let mut lab = lab().await;
    let subscribe = ConfirmedServiceChoice::SUBSCRIBE_COV;
    let client = Arc::clone(&lab.client);
    let object = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
    let managing = tokio::spawn(async move {
        let options = ManagedCovSubscriptionOptions::default();
        client
            .manage_cov_subscription(DEVICE_MAC, 1, object, false, 60, options)
            .await
    });
    let first = lab.request(0).await.invoke_id;
    lab.answer(&simple_ack(first, subscribe)).await;
    let subscription = managing.await.unwrap().unwrap();
    let record = lab.only_record();
    assert_eq!(record.origin, Origin::Caller);
    assert_eq!(record.service, Service::Confirmed(subscribe));

    // Time passes to the renewal, which the subscription's task sends.
    let renewal = lab.request(1).await.invoke_id;
    lab.answer(&simple_ack(renewal, subscribe)).await;
    let record = timeout(Duration::from_secs(600), lab.records.recv())
        .await
        .expect("the renewal's record")
        .unwrap();
    assert_eq!(record.origin, Origin::CovRenewal);
    assert!(record.origin.is_clients_own());
    assert_eq!(record.invoke_id, Some(renewal));
    assert_eq!(record.destination, device());
    subscription.stop().await;
}

/// A request run under `host::with_origin` is recorded with that origin,
/// and a scope inside another takes its place (#3164).
#[tokio::test(start_paused = true)]
async fn a_hosts_origin_names_its_requests() {
    let mut lab = lab().await;
    let client = Arc::clone(&lab.client);
    let service = UnconfirmedServiceChoice::UNCONFIRMED_TEXT_MESSAGE;
    let poll = crate::host::with_origin(Origin::WatchPoll, async {
        client.unconfirmed_request(DEVICE_MAC, service, &[1]).await
    });
    poll.await.unwrap();
    assert_eq!(lab.only_record().origin, Origin::WatchPoll);
    let check = crate::host::with_origin(Origin::WatchCheck, async {
        client.unconfirmed_request(DEVICE_MAC, service, &[2]).await
    });
    crate::host::with_origin(Origin::WatchPoll, check)
        .await
        .unwrap();
    assert_eq!(lab.only_record().origin, Origin::WatchCheck);
    assert!(Origin::WatchCheck.is_clients_own());
}

/// A full queue drops the record and counts it, and the request it was
/// for returns as it would have.
#[tokio::test(start_paused = true)]
async fn a_full_queue_drops_and_counts_and_delays_nothing() {
    let mut lab = lab_with(config(0), 1).await;
    for _ in 0..3 {
        let frames = lab.link.sent().len();
        let client = Arc::clone(&lab.client);
        let call =
            tokio::spawn(async move { client.confirmed_request(DEVICE_MAC, WRITE, &[1]).await });
        let invoke_id = lab.request(frames).await.invoke_id;
        let before = tokio::time::Instant::now();
        lab.answer(&simple_ack(invoke_id, WRITE)).await;
        call.await.unwrap().unwrap();
        assert_eq!(tokio::time::Instant::now(), before, "no wait for room");
    }
    let counters = lab.sink.counters();
    assert_eq!((counters.delivered, counters.dropped), (1, 2));
    assert!(lab.records.try_recv().is_ok());
    assert!(lab.records.try_recv().is_err());
}

/// DeviceCommunicationControl and ReinitializeDevice carry a password.
/// Their records hold the request's length and nothing of its body: no
/// text of the record has the password, and no field of it could.
#[tokio::test(start_paused = true)]
async fn a_record_holds_no_octet_of_a_password() {
    const PASSWORD: &str = "hunter2-Zq9";
    let mut lab = lab().await;
    for reinitialize in [false, true] {
        let frames = lab.link.sent().len();
        let client = Arc::clone(&lab.client);
        let call = tokio::spawn(async move {
            let password = Some(PASSWORD.to_string());
            if reinitialize {
                let state = ReinitializedState::WARMSTART;
                client
                    .reinitialize_device(DEVICE_MAC, state, password)
                    .await
            } else {
                let disable = EnableDisable::DISABLE_INITIATION;
                client
                    .device_communication_control(DEVICE_MAC, disable, Some(5), password)
                    .await
            }
        });
        let request = lab.request(frames).await;
        let body = request.service_request.clone();
        let on_the_wire = body.windows(PASSWORD.len());
        assert!(
            { on_the_wire }.any(|window| window == PASSWORD.as_bytes()),
            "the request carries the password"
        );
        lab.answer(&simple_ack(request.invoke_id, request.service_choice))
            .await;
        call.await.unwrap().unwrap();
        let record = lab.only_record();
        assert_eq!(record.request_data_octets, body.len());
        let text = format!("{record:?}");
        assert!(!text.contains(PASSWORD), "{text}");
        // Every field, so that a new one is looked at here: the only
        // octets a record holds are the addresses in its destination.
        let RequestRecord {
            destination,
            device_instance: _,
            service: _,
            invoke_id: _,
            origin: _,
            request_data_octets: _,
            request_segmented: _,
            response_data_octets: _,
            retries: _,
            waited: _,
            round_trip: _,
            ended_at: _,
            outcome: _,
        } = record;
        assert_eq!(destination, device());
    }
}

#[path = "outcome_entry_tests.rs"]
mod entry;

#[path = "outcome_receive_end_tests.rs"]
mod receive_end;
