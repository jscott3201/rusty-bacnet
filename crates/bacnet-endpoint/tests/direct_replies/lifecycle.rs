use super::*;
use bacnet_endpoint::{Node, read_only_server};
use bacnet_transport::link::Prebuilt;
use bacnet_transport::{port::DirectResponseScope, sc::WebSocketPort};
use std::time::Duration;

/// The session's server answers a peer's request on its direct connection.
/// That answer can't pass ordinary sends held behind the client's (it goes
/// by its saved route), so here it waits on the database the test holds. A
/// stop or a drop of the session cancels it (#2617): the server's request
/// work ends with it, the peer never gets the answer, and the saved route
/// dies with the listener.
async fn node_pending_response(stop: bool) {
    let ca = TestCa::new();
    let (mut f, port) = Fixture::new(&ca).await;
    let mut node = Node::builder(Prebuilt::new(port))
        .device(node())
        .database(database("owned"))
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    node.start().await.unwrap();
    let mut a = f.peer(ca.tls("A"), None).await;
    let admitted = f.capture(&mut a, &read_name(10), None).await;
    let saved = admitted.direct_response.clone().unwrap();
    let database = std::sync::Arc::clone(node.server().unwrap().database());
    let guard = database.write().await;
    f.feed(admitted).await;
    let server = node.server().unwrap();
    spin_until_for(STEP, "the request to be admitted", async || {
        server.request_admission_counters().confirmed_active != 0
    })
    .await;
    let read = a.ws.recv();
    tokio::pin!(read);
    if stop {
        let stopping = node.stop();
        tokio::pin!(stopping);
        let _ = futures_util::poll!(&mut stopping);
        drop(guard);
        bounded_for(STEP, stopping).await.unwrap();
    } else {
        drop(node);
        drop(guard);
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        futures_util::poll!(&mut read).is_pending(),
        "a cancelled answer reached the peer"
    );
    assert!(f.generic.try_recv().is_err());
    f.listener.stop().await;
    assert_eq!(f.listener.active_connections(), 0);
    assert!(
        saved
            .send(&[1, 0, 0x60, 10, 9], &DirectResponseScope::default())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn live_node_stop_cancels_the_servers_queued_direct_answer() {
    node_pending_response(true).await;
}
#[tokio::test]
async fn live_node_drop_cancels_the_servers_queued_direct_answer() {
    node_pending_response(false).await;
}
