//! A recording client whose receive side ends (#3149, #3160): the request
//! open at that moment and the one made after it each make one record,
//! for an end nobody asked for and for the client's own stop.

use bacnet_transport::port::ReceivedNpdu;

use super::*;

struct Rig {
    client: Client,
    /// The link's receive queue: dropping it ends the receive side.
    inbound: Option<mpsc::Sender<ReceivedNpdu>>,
    link: TestTransportHandle,
    records: mpsc::Receiver<RequestRecord>,
}

impl Rig {
    async fn new() -> Self {
        let (inbound, inbound_rx) = mpsc::channel(16);
        let transport = TestTransport::builder()
            .local_mac(CLIENT_MAC)
            .inbound(inbound_rx)
            .build();
        let link = transport.handle();
        let (sink, records) = channel(8);
        let options = ClientOptions::default().with_request_records(Arc::new(sink));
        let client = BACnetClient::start_with_options(config(0), transport, options)
            .await
            .unwrap();
        Self {
            client: Arc::new(client),
            inbound: Some(inbound),
            link,
            records,
        }
    }

    /// A write to the device in a task, once its frame has gone: the
    /// call, and the invoke ID on the wire.
    async fn open_request(&self) -> (tokio::task::JoinHandle<Result<Bytes, Error>>, u8) {
        let client = Arc::clone(&self.client);
        let call =
            tokio::spawn(async move { client.confirmed_request(DEVICE_MAC, WRITE, &[1]).await });
        let sent = self.link.sent();
        timeout(Duration::from_secs(600), sent.wait_for_len(1))
            .await
            .expect("the request went out");
        match sent.frame(0).apdu() {
            Apdu::ConfirmedRequest(request) => (call, request.invoke_id),
            other => panic!("a ConfirmedRequest, not {other:?}"),
        }
    }

    /// The one record made so far.
    fn only_record(&mut self) -> RequestRecord {
        let record = self.records.try_recv().expect("a record");
        assert!(self.records.try_recv().is_err(), "one record a request");
        record
    }
}

/// The link's receive queue closes under the client: the open request
/// failed for the receive side's end and may have been carried out; the
/// next is refused for it, with nothing sent.
#[tokio::test(start_paused = true)]
async fn a_receive_end_nobody_asked_for_is_recorded_for_each_request() {
    let mut rig = Rig::new().await;
    let (open, invoke_id) = rig.open_request().await;
    drop(rig.inbound.take());
    let result = open.await.unwrap();
    assert!(
        matches!(result, Err(Error::ReceiveEnded { sent: true })),
        "{result:?}"
    );
    let record = rig.only_record();
    let cause = FailureCause::ReceiveEnded;
    assert_eq!(record.outcome, Outcome::Failed { cause });
    assert_eq!(record.invoke_id, Some(invoke_id));

    let result = rig.client.confirmed_request(DEVICE_MAC, WRITE, &[2]).await;
    assert!(
        matches!(result, Err(Error::ReceiveEnded { sent: false })),
        "{result:?}"
    );
    let record = rig.only_record();
    assert_eq!((record.outcome, record.invoke_id), (Outcome::NotSent, None));
    assert_eq!(rig.link.sent().len(), 1, "the refused request sent nothing");
}

/// The client's own stop: the open request is cut off, as stopped, and
/// the next is refused as closed and recorded as not sent.
#[tokio::test(start_paused = true)]
async fn a_stop_is_recorded_for_the_open_request_and_the_next() {
    let mut rig = Rig::new().await;
    let (open, invoke_id) = rig.open_request().await;
    rig.client.stop().await.unwrap();
    let result = open.await.unwrap();
    assert!(
        matches!(result, Err(Error::RequestCutOff { sent: true })),
        "{result:?}"
    );
    let record = rig.only_record();
    let cause = FailureCause::Stopped;
    assert_eq!(record.outcome, Outcome::Failed { cause });
    assert_eq!(record.invoke_id, Some(invoke_id));

    let result = rig.client.confirmed_request(DEVICE_MAC, WRITE, &[2]).await;
    let closed = bacnet_types::error::Lifecycle::Closed;
    assert!(
        matches!(&result, Err(Error::State(state, _)) if *state == closed),
        "{result:?}"
    );
    let record = rig.only_record();
    assert_eq!((record.outcome, record.invoke_id), (Outcome::NotSent, None));
    assert_eq!(rig.link.sent().len(), 1, "the refused request sent nothing");
}
