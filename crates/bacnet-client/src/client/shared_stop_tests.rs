//! A client stopped through a shared reference (#2637): what a request
//! waiting for its answer gets, and one still sending its frame, what a
//! request made while the stop runs or after it gets, and stops beside
//! each other. The link's stop is held open
//! by a gate, so a request made then would still reach the wire unless the
//! client refuses it itself.

use std::sync::Arc;

use bacnet_transport::test_transport::{StartMode, TestTransport, TestTransportHandle};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::{Error, Lifecycle};
use tokio::sync::Semaphore;
use tokio::time::{Duration, timeout};

use super::{BACnetClient, ClientConfig};

const CLIENT_MAC: &[u8] = &[0x01];
const SERVER_MAC: &[u8] = &[0x02];

/// Well inside the default APDU timeout (6 s): a request that ends within
/// it ended because of the stop, not its own timer.
const PROMPT: Duration = Duration::from_secs(1);

/// A client on a test link whose stop waits, before the link stops, for a
/// permit of `held`.
async fn client(held: &Arc<Semaphore>) -> (Arc<BACnetClient<TestTransport>>, TestTransportHandle) {
    let held = Arc::clone(held);
    let transport = TestTransport::builder()
        .local_mac(CLIENT_MAC)
        .start(StartMode::Fresh(64))
        .before_stop(move || {
            let held = Arc::clone(&held);
            async move {
                held.acquire().await.expect("the gate stays open").forget();
                Ok(())
            }
        })
        .build();
    let handle = transport.handle();
    let client = BACnetClient::start(ClientConfig::default(), transport)
        .await
        .unwrap();
    (Arc::new(client), handle)
}

/// A WriteProperty to the test link's server, on a clone of `client`.
fn request(
    client: &Arc<BACnetClient<TestTransport>>,
    data: u8,
) -> impl Future<Output = Result<bytes::Bytes, Error>> + Send + 'static {
    let client = Arc::clone(client);
    async move {
        client
            .confirmed_request(SERVER_MAC, ConfirmedServiceChoice::WRITE_PROPERTY, &[data])
            .await
    }
}

/// A stopped client's refusal of a confirmed request: closed for good, and
/// saying the client stopped.
fn refused_as_stopped(result: &Result<bytes::Bytes, Error>) -> bool {
    matches!(result, Err(error @ Error::State(Lifecycle::Closed, _))
        if error.to_string().contains("client stopped"))
}

#[tokio::test(start_paused = true)]
async fn a_stop_cuts_off_the_request_waiting_and_refuses_the_next_before_it_is_sent() {
    let held = Arc::new(Semaphore::new(0));
    let (client, handle) = client(&held).await;
    let waiting = tokio::spawn(request(&client, 0x0C));
    timeout(PROMPT, handle.sent().wait_for_len(1))
        .await
        .expect("the request went out");

    let stopping = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.stop().await }
    });
    // It ends at once, while the link's stop is still held.
    let ended = timeout(PROMPT, waiting)
        .await
        .expect("the request still waits")
        .unwrap();
    assert!(
        matches!(ended, Err(Error::RequestCutOff { sent: true })),
        "{ended:?}"
    );
    // The link still runs, and the client refuses a new request itself.
    let refused = timeout(PROMPT, request(&client, 0x0D))
        .await
        .expect("the request waits");
    assert!(refused_as_stopped(&refused), "{refused:?}");
    assert_eq!(handle.sent().len(), 1, "nothing more went out");
    assert!(!stopping.is_finished(), "the link's stop is held");

    held.add_permits(1);
    timeout(PROMPT, stopping).await.unwrap().unwrap().unwrap();
    let refused = request(&client, 0x0E).await;
    assert!(refused_as_stopped(&refused), "{refused:?}");
    assert_eq!(handle.sent().len(), 1);
}

/// A request registered before the stop, its frame still in the link's
/// send, ends once that send does: cut off, or refused by the stopped
/// link. It never waits for an answer nothing would deliver. (The test
/// link holds the send until released; a real link's send ends.)
#[tokio::test(start_paused = true)]
async fn a_request_registered_before_the_stop_ends_and_does_not_hang() {
    let open = Arc::new(Semaphore::new(1));
    let (client, handle) = client(&open).await;
    handle.block_next_send();
    let sending = tokio::spawn(request(&client, 0x0C));
    timeout(PROMPT, handle.wait_blocked())
        .await
        .expect("the request is registered and sending");

    timeout(PROMPT, client.stop()).await.unwrap().unwrap();
    assert!(!sending.is_finished(), "its send is still held");
    handle.release_sends(1);
    let ended = timeout(PROMPT, sending)
        .await
        .expect("the request still waits")
        .unwrap();
    let stopped = bacnet_transport::port::stopped();
    assert!(
        matches!(&ended, Err(Error::RequestCutOff { sent: true }))
            || matches!(&ended, Err(error) if error.to_string() == stopped.to_string()),
        "{ended:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn stops_beside_each_other_both_wait_for_the_stop_and_a_later_one_returns() {
    let held = Arc::new(Semaphore::new(0));
    let (client, _handle) = client(&held).await;
    let stop = |client: &Arc<BACnetClient<TestTransport>>| {
        let client = Arc::clone(client);
        tokio::spawn(async move { client.stop().await })
    };
    let (first, second) = (stop(&client), stop(&client));
    tokio::time::sleep(PROMPT).await;
    assert!(
        !first.is_finished() && !second.is_finished(),
        "both wait for the link's stop"
    );

    // One permit: the link's stop runs once, and both return.
    held.add_permits(1);
    timeout(PROMPT, first).await.unwrap().unwrap().unwrap();
    timeout(PROMPT, second).await.unwrap().unwrap().unwrap();
    timeout(PROMPT, client.stop()).await.unwrap().unwrap();
    let tasks = client.owned_tasks();
    assert!(tasks.each().all(|task| task.abort.is_finished()));
}

/// The invoke IDs still leased from the client's coordinator.
fn leased(client: &BACnetClient<TestTransport>) -> usize {
    client.tsm.lock().coordinated_active_count()
}

/// A stop ends the open request at once and keeps its invoke ID leased
/// until the link has stopped (#3024): until then the frame could still
/// leave.
#[tokio::test(start_paused = true)]
async fn a_stop_keeps_the_ended_requests_invoke_id_until_the_link_has_stopped() {
    let held = Arc::new(Semaphore::new(0));
    let (client, handle) = client(&held).await;
    let waiting = tokio::spawn(request(&client, 0x0C));
    timeout(PROMPT, handle.sent().wait_for_len(1))
        .await
        .expect("the request went out");
    assert_eq!(leased(&client), 1);

    let stopping = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.stop().await }
    });
    let ended = timeout(PROMPT, waiting).await.unwrap().unwrap();
    assert!(
        matches!(ended, Err(Error::RequestCutOff { sent: true })),
        "{ended:?}"
    );
    // Well past the APDU timeout, with the link's stop still held.
    tokio::time::sleep(client.apdu_timeout() * 3).await;
    assert!(!stopping.is_finished(), "the link's stop is held");
    assert_eq!(leased(&client), 1, "held while the link still runs");

    held.add_permits(1);
    timeout(PROMPT, stopping).await.unwrap().unwrap().unwrap();
    assert_eq!(leased(&client), 0, "the link has stopped");
}

/// The hold ends with the stop's future, however that ends: dropped while
/// the link's stop waits, or with the error the link's stop returned.
#[tokio::test(start_paused = true)]
async fn a_stop_that_is_dropped_or_fails_still_gives_the_invoke_ids_back() {
    // Dropped part-way.
    let held = Arc::new(Semaphore::new(0));
    let (client, handle) = client(&held).await;
    let waiting = tokio::spawn(request(&client, 0x0C));
    timeout(PROMPT, handle.sent().wait_for_len(1))
        .await
        .expect("the request went out");
    assert!(
        timeout(PROMPT, client.stop()).await.is_err(),
        "the link's stop is held, and the stop is dropped there"
    );
    assert!(timeout(PROMPT, waiting).await.unwrap().unwrap().is_err());
    assert_eq!(leased(&client), 0);

    // A link whose stop fails.
    let transport = TestTransport::builder()
        .local_mac(CLIENT_MAC)
        .start(StartMode::Fresh(64))
        .on_stop(|| async {
            Err(Error::Transport(std::io::Error::other(
                "the link's stop failed",
            )))
        })
        .build();
    let handle = transport.handle();
    let client = Arc::new(
        BACnetClient::start(ClientConfig::default(), transport)
            .await
            .unwrap(),
    );
    let waiting = tokio::spawn(request(&client, 0x0C));
    timeout(PROMPT, handle.sent().wait_for_len(1))
        .await
        .expect("the request went out");
    let stopped = timeout(PROMPT, client.stop()).await.unwrap();
    assert!(stopped.is_err(), "{stopped:?}");
    assert!(timeout(PROMPT, waiting).await.unwrap().unwrap().is_err());
    assert_eq!(leased(&client), 0);
}
