//! The record of a question for the network's number (#3157): one for each
//! question sent in a caller's task, before the record of the request it
//! goes ahead of, and none for a question the client's own tasks send.
use super::asking::{Gated, Site, assert_ask, assert_who_is, gated_with, open_site_from};
use super::local_routes::{
    PEER, REMOTE_NETWORK, ROUTER, THIS_NETWORK, i_am, relayed_from, send_to_client,
};
use super::*;
use crate::client::outcome::{Destination, Origin, Outcome, RequestRecord, Service, channel};
use crate::client::{BACnetClient, Broadcast, ClientConfig, ClientOptions, NetworkNumberSource};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::MacAddr;
use bacnet_types::enums::UnconfirmedServiceChoice;
use bacnet_types::error::Error;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::time::Duration;

const WHO_IS: Service = Service::Unconfirmed(UnconfirmedServiceChoice::WHO_IS);
const QUESTION: Service = Service::WhatIsNetworkNumber;

struct Records(mpsc::Receiver<RequestRecord>);

impl Records {
    /// The records made since the last look.
    fn made(&mut self) -> Vec<RequestRecord> {
        std::iter::from_fn(|| self.0.try_recv().ok()).collect()
    }

    /// The same, each as its service and how it ended.
    fn ends(&mut self) -> Vec<(Service, Outcome)> {
        let made = self.made();
        made.iter()
            .map(|record| (record.service, record.outcome))
            .collect()
    }
}

/// Options whose records queue.
fn recorded() -> (ClientOptions, Records) {
    let (sink, records) = channel(64);
    let options = ClientOptions::default().with_request_records(Arc::new(sink));
    (options, Records(records))
}

/// A client whose number comes from `source`, and its records.
async fn recorded_site(source: NetworkNumberSource) -> (Site, Records) {
    let (options, records) = recorded();
    let options = options.with_network_number(source);
    let site = open_site_from(true, ClientConfig::default(), options).await;
    (site, records)
}

/// The question before the first Who-Is is in the records once, ahead of
/// the Who-Is's own, and says what it was; the next Who-Is has one record.
#[tokio::test(start_paused = true)]
async fn the_question_before_a_who_is_is_recorded_once() {
    let (site, mut records) = recorded_site(NetworkNumberSource::AskAsNeeded).await;
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let frames = site.sent.frames();
    assert_ask(&frames[0]);
    assert_who_is(&frames[1]);
    let made = records.made();
    assert_eq!(made.len(), 2, "a record a frame: {made:?}");
    let question = &made[0];
    assert_eq!(question.service, QUESTION);
    assert_eq!(question.destination, Destination::LocalBroadcast);
    assert_eq!(question.outcome, Outcome::Sent);
    assert_eq!(question.origin, Origin::Caller);
    assert_eq!((question.device_instance, question.invoke_id), (None, None));
    assert_eq!(question.request_data_octets, 0);
    assert_eq!(question.response_data_octets, 0);
    assert!(!question.request_segmented);
    assert_eq!((question.retries, question.round_trip), (0, None));
    assert_eq!(question.waited, Duration::ZERO);
    assert_eq!(made[1].service, WHO_IS);

    site.client.who_is(Broadcast::Global, None).await.unwrap();
    assert_eq!(records.ends(), [(WHO_IS, Outcome::Sent)]);
    site.client.stop().await.unwrap();
}

/// A client that doesn't ask by itself has one frame and one record for a
/// Who-Is.
#[tokio::test(start_paused = true)]
async fn on_call_and_given_a_who_is_is_one_record() {
    for source in [
        NetworkNumberSource::AskOnCall,
        NetworkNumberSource::Given(THIS_NETWORK),
    ] {
        let (site, mut records) = recorded_site(source).await;
        site.client.who_is(Broadcast::Global, None).await.unwrap();
        assert_eq!(site.settled().await.len(), 1, "{source:?}");
        assert_eq!(records.ends(), [(WHO_IS, Outcome::Sent)], "{source:?}");
        site.client.stop().await.unwrap();
    }
}

/// A question the link refused is recorded as not sent. The Who-Is goes
/// all the same, and the next one's question has a record of its own.
#[tokio::test(start_paused = true)]
async fn a_question_the_link_refused_is_recorded_as_not_sent() {
    let (site, mut records) = recorded_site(NetworkNumberSource::AskAsNeeded).await;
    site.handle.fail_next_send();
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let refused = [(QUESTION, Outcome::NotSent), (WHO_IS, Outcome::Sent)];
    assert_eq!(records.ends(), refused);
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let sent = [(QUESTION, Outcome::Sent), (WHO_IS, Outcome::Sent)];
    assert_eq!(records.ends(), sent);
    site.handle.fail_next_send();
    assert!(site.client.what_is_network_number(None).await.is_err());
    assert_eq!(records.ends(), [(QUESTION, Outcome::NotSent)]);
    site.client.stop().await.unwrap();
}

/// The application's own question names where it went: every station on
/// the link, by no MAC or by the link's broadcast MAC, or the one asked.
/// An empty MAC names no station: refused before anything is sent, with no
/// record, as for any request to one (#2588).
#[tokio::test(start_paused = true)]
async fn the_applications_question_records_whom_it_asked() {
    const EVERYONE: &[u8] = &[0xFF];
    let (options, mut records) = recorded();
    let options = options.with_network_number(NetworkNumberSource::AskOnCall);
    let transport = TestTransport::builder()
        .local_mac(&[1])
        .broadcast_mac(EVERYONE)
        .number_controls()
        .build();
    let sent = transport.sent();
    let client = BACnetClient::start_with_options(ClientConfig::default(), transport, options)
        .await
        .unwrap();
    let station = Destination::Station {
        network: 0,
        mac: MacAddr::from_slice(&PEER),
        router: None,
    };
    for (asked, destination) in [
        (None, Destination::LocalBroadcast),
        (Some(EVERYONE), Destination::LocalBroadcast),
        (Some(&PEER[..]), station),
    ] {
        client.what_is_network_number(asked).await.unwrap();
        let frame = sent.take().remove(0);
        let broadcast = destination == Destination::LocalBroadcast;
        assert_eq!(frame.broadcast, broadcast, "{asked:?}");
        let made = records.made();
        assert_eq!(made.len(), 1, "{asked:?}: {made:?}");
        assert_eq!(made[0].service, QUESTION);
        assert_eq!(made[0].destination, destination, "{asked:?}");
    }
    let refused = client.what_is_network_number(Some(&[])).await;
    assert!(
        matches!(refused, Err(Error::InvalidArgument(_))),
        "{refused:?}"
    );
    assert!(sent.take().is_empty(), "nothing was sent");
    assert_eq!(records.ends(), []);
    client.stop().await.unwrap();
}

/// `add_routed_device` asks in the caller's task, so its question makes a
/// record; the second registration asks nothing and makes none.
#[tokio::test(start_paused = true)]
async fn a_routed_registrations_question_is_recorded() {
    let (site, mut records) = recorded_site(NetworkNumberSource::AskAsNeeded).await;
    site.add_routed(10, REMOTE_NETWORK, &[4]).await;
    assert_eq!(records.ends(), [(QUESTION, Outcome::Sent)]);
    site.add_routed(11, REMOTE_NETWORK, &[5]).await;
    assert_eq!(records.ends(), []);
    site.client.stop().await.unwrap();
}

/// The questions the client's own tasks send, for a routed I-Am, a link
/// return and an unasked announcement, have no caller and make no record.
#[tokio::test(start_paused = true)]
async fn the_clients_own_questions_make_no_record() {
    let (site, mut records) = recorded_site(NetworkNumberSource::AskAsNeeded).await;
    let routed = relayed_from(REMOTE_NETWORK, &[4]);
    send_to_client(&site.inbound, &i_am(10), &ROUTER, routed).await;
    assert_eq!(site.settled().await.len(), 1, "for the routed I-Am");
    site.link_returns();
    assert_eq!(site.settled().await.len(), 2, "for the link's return");
    // Past the window, so the announcement answers neither question.
    tokio::time::sleep(Duration::from_secs(20)).await;
    broadcast_from(&site.inbound, &number(THIS_NETWORK, 1), &ROUTER).await;
    let frames = site.settled().await;
    assert_eq!(frames.len(), 3, "for the announcement");
    frames.iter().for_each(assert_ask);
    assert_eq!(records.ends(), []);
    site.client.stop().await.unwrap();
}

async fn held() -> (Gated, Records) {
    let (options, records) = recorded();
    (gated_with(options).await, records)
}

/// Two Who-Is that need the number at once share one question: one record
/// of it, from the call that sent it.
#[tokio::test(start_paused = true)]
async fn a_shared_question_makes_one_record() {
    let (site, mut records) = held().await;
    let release = async {
        site.entered.acquire().await.unwrap().forget();
        tokio::time::sleep(Duration::from_millis(10)).await;
        site.gate.add_permits(10);
    };
    let (first, second, ()) = bounded(async {
        tokio::join!(
            site.client.who_is(Broadcast::Global, None),
            site.client.who_is(Broadcast::Global, None),
            release
        )
    })
    .await;
    first.unwrap();
    second.unwrap();
    assert_eq!(site.asks(), 1);
    let made = records.ends();
    assert_eq!(made.len(), 3, "{made:?}");
    assert_eq!(made[0], (QUESTION, Outcome::Sent));
    assert_eq!(made[1..], [(WHO_IS, Outcome::Sent); 2]);
    site.client.stop().await.unwrap();
}

/// A Who-Is given up while its question is in its send makes no record of
/// either.
#[tokio::test(start_paused = true)]
async fn a_question_given_up_in_its_send_makes_no_record() {
    let (site, mut records) = held().await;
    let who_is = site.client.who_is(Broadcast::Global, None);
    let given_up = tokio::time::timeout(Duration::from_millis(100), who_is);
    assert!(given_up.await.is_err(), "held in the send, then dropped");
    assert_eq!(records.ends(), []);
    site.client.stop().await.unwrap();
}
