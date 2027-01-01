//! Criterion suite: what a BACnet/SC hub's relay costs with 100 and 500
//! clients connected over mutual TLS (#2919).
//!
//! Every client is a bare WebSocket that has registered with the hub, in
//! the same process, so the numbers hold the hub's relay, both ends' TLS
//! and the loopback sockets, and no BACnet stack above them. Three shapes
//! run for each hub size, each with a 50-octet and a 1,400-octet NPDU:
//!
//! - `unicast`: one client sends 100 messages to one other client.
//! - `unicast_ring`: every client sends one message to its neighbour at the
//!   same time, so every connection's relay runs at once.
//! - `broadcast`: one client sends one broadcast and every other client
//!   receives it.
//!
//! The hub probes a client that has sent nothing for 60 seconds and
//! retires one that stays silent for 360. No client is silent that long:
//! every client sends in each `unicast_ring` group, the groups run in turn
//! and each takes well under a minute, and a client answers a probe the
//! next time it reads. A retired client would end the run with "hub
//! closed", not shorten a measurement.
//!
//! 500 clients hold about 1,000 sockets in this process: raise the open
//! file limit first (`ulimit -n 4096`). A size whose clients cannot all
//! connect is skipped with a note.
#![allow(clippy::print_stderr)] // benchmarks note skipped setups on the console
use std::time::Duration;

use bytes::{BufMut, Bytes, BytesMut};
use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use futures_util::future::join_all;
use futures_util::{SinkExt, StreamExt};
use tokio::runtime::Runtime;
use tokio_tungstenite::tungstenite::ClientRequestBuilder;
use tokio_tungstenite::tungstenite::protocol::Message;

use bacnet_benchmarks::sc_helpers::{
    CertMaterial, TlsClientWs, connect_ws_tls, generate_test_certs, make_client_tls_config_mtls,
    try_make_hub_tls_config,
};
use bacnet_transport::sc_frame::{BACNET_SC_HUB_SUBPROTOCOL, BROADCAST_VMAC, Vmac};
use bacnet_transport::sc_hub::{
    ScHub, ScHubAdmissionLimits, ScHubBroadcastRatePolicy, ScHubHandshakeTimeouts,
};

/// BVLC function octets (Annex AB.2) of the messages the clients build and
/// read by hand, so the suite measures the same wire on any codec API.
const ENCAPSULATED_NPDU: u8 = 0x01;
const CONNECT_REQUEST: u8 = 0x06;
const CONNECT_ACCEPT: u8 = 0x07;
const HEARTBEAT_REQUEST: u8 = 0x0A;
const HEARTBEAT_ACK: u8 = 0x0B;

/// Control octet with only the destination address present.
const CONTROL_DESTINATION: u8 = 0x04;

/// Messages one `unicast` iteration relays.
const UNICAST_BATCH: usize = 100;

/// Clients dialled at once during setup, under the hub's handshake caps.
const DIAL_CHUNK: usize = 16;

/// The rate the suite lets one sender broadcast at, far above what it
/// reaches, so the hub's broadcast budget never drops a measured message.
const UNLIMITED_BROADCASTS: u64 = 1_000_000_000;

fn client_vmac(index: usize) -> Vmac {
    let index = u16::try_from(index + 1).unwrap().to_be_bytes();
    [0x02, 0, 0, 0, index[0], index[1]]
}

fn client_uuid(index: usize) -> [u8; 16] {
    let mut uuid = [0x5A; 16];
    uuid[..6].copy_from_slice(&client_vmac(index));
    uuid
}

/// An Encapsulated-NPDU for `destination` carrying `npdu_len` octets: an
/// NPDU header with no routing and an unconfirmed request, padded.
fn npdu_frame(destination: Vmac, npdu_len: usize) -> Bytes {
    let mut frame = BytesMut::with_capacity(10 + npdu_len);
    frame.put_u8(ENCAPSULATED_NPDU);
    frame.put_u8(CONTROL_DESTINATION);
    frame.put_u16(0x4242);
    frame.put_slice(&destination);
    frame.put_slice(&[0x01, 0x00, 0x10, 0x08]);
    frame.resize(10 + npdu_len, 0);
    frame.freeze()
}

/// Read until the next relayed Encapsulated-NPDU, answering the hub's
/// heartbeat probes on the way.
async fn next_npdu(ws: &mut TlsClientWs) {
    loop {
        let message = ws.next().await.expect("hub closed").expect("read failed");
        let Message::Binary(data) = message else {
            continue;
        };
        match data.first() {
            Some(&ENCAPSULATED_NPDU) => return,
            Some(&HEARTBEAT_REQUEST) => {
                let ack = Bytes::from(vec![HEARTBEAT_ACK, 0, data[2], data[3]]);
                ws.send(Message::Binary(ack)).await.expect("ack failed");
            }
            _ => {}
        }
    }
}

async fn connect_client(
    url: &str,
    certs: &CertMaterial,
    index: usize,
) -> Result<TlsClientWs, String> {
    let request = ClientRequestBuilder::new(url.parse().map_err(|e| format!("{e}"))?)
        .with_sub_protocol(BACNET_SC_HUB_SUBPROTOCOL);
    let (mut ws, _) = connect_ws_tls(request, make_client_tls_config_mtls(certs))
        .await
        .map_err(|e| format!("dial: {e}"))?;
    let mut connect = BytesMut::with_capacity(30);
    connect.put_u8(CONNECT_REQUEST);
    connect.put_u8(0);
    connect.put_u16(1);
    connect.put_slice(&client_vmac(index));
    connect.put_slice(&client_uuid(index));
    connect.put_u16(1476);
    connect.put_u16(1476);
    ws.send(Message::Binary(connect.freeze()))
        .await
        .map_err(|e| format!("Connect-Request: {e}"))?;
    match tokio::time::timeout(Duration::from_secs(10), ws.next()).await {
        Ok(Some(Ok(Message::Binary(data)))) if data.first() == Some(&CONNECT_ACCEPT) => Ok(ws),
        other => Err(format!("no Connect-Accept: {other:?}")),
    }
}

/// A hub with `count` registered clients.
async fn start_site(
    certs: &CertMaterial,
    count: usize,
) -> Result<(ScHub, Vec<TlsClientWs>), String> {
    let tls = try_make_hub_tls_config(certs)
        .map_err(|e| format!("{e}"))?
        .with_admission_limits(
            ScHubAdmissionLimits::new(count + 8, 256, 256).map_err(|e| format!("{e}"))?,
        )
        .with_broadcast_rate_policy(
            ScHubBroadcastRatePolicy::new(
                UNLIMITED_BROADCASTS,
                UNLIMITED_BROADCASTS,
                UNLIMITED_BROADCASTS,
                UNLIMITED_BROADCASTS,
            )
            .map_err(|e| format!("{e}"))?,
        );
    let hub = ScHub::start_with_tls_config(
        "127.0.0.1:0",
        tls,
        [0x02, 0xFF, 0, 0, 0, 0],
        [0x48; 16],
        ScHubHandshakeTimeouts::default(),
    )
    .await
    .map_err(|e| format!("{e}"))?;
    let port = hub.local_addr().ok_or("hub has no address")?.port();
    let url = format!("wss://localhost:{port}");

    let mut clients = Vec::with_capacity(count);
    let indexes: Vec<usize> = (0..count).collect();
    for chunk in indexes.chunks(DIAL_CHUNK) {
        let dialled = join_all(
            chunk
                .iter()
                .map(|&index| connect_client(&url, certs, index)),
        )
        .await;
        for client in dialled {
            clients.push(client?);
        }
    }
    Ok((hub, clients))
}

/// Client 0 sends [`UNICAST_BATCH`] messages to client 1, which reads them.
async fn unicast_round(clients: &mut [TlsClientWs], frame: &Bytes) {
    let [sender, receiver, ..] = clients else {
        panic!("needs two clients");
    };
    let send = async {
        for _ in 0..UNICAST_BATCH {
            sender.feed(Message::Binary(frame.clone())).await.unwrap();
        }
        sender.flush().await.unwrap();
    };
    let receive = async {
        for _ in 0..UNICAST_BATCH {
            next_npdu(receiver).await;
        }
    };
    tokio::join!(send, receive);
}

/// Every client sends its frame, addressed to the next client, and reads
/// the one the client before it sent.
async fn ring_round(clients: &mut [TlsClientWs], frames: &[Bytes]) {
    join_all(
        clients
            .iter_mut()
            .zip(frames)
            .map(|(ws, frame)| async move {
                ws.send(Message::Binary(frame.clone())).await.unwrap();
                next_npdu(ws).await;
            }),
    )
    .await;
}

/// Client 0 sends one broadcast; every other client reads it.
async fn broadcast_round(clients: &mut [TlsClientWs], frame: &Bytes) {
    let (sender, receivers) = clients.split_first_mut().unwrap();
    sender.send(Message::Binary(frame.clone())).await.unwrap();
    join_all(receivers.iter_mut().map(next_npdu)).await;
}

fn bench_sc_hub_relay(c: &mut Criterion) {
    let rt = Runtime::new().unwrap();
    let certs = generate_test_certs();

    for count in [100usize, 500] {
        let (mut hub, mut clients) = match rt.block_on(start_site(&certs, count)) {
            Ok(site) => site,
            Err(error) => {
                eprintln!("sc_hub_relay: skipping {count} clients: {error}");
                continue;
            }
        };

        for npdu_len in [50usize, 1400] {
            let parameter = format!("{count}_clients/{npdu_len}_octets");

            let mut group = c.benchmark_group("sc_hub_relay_unicast");
            group.throughput(Throughput::Elements(UNICAST_BATCH as u64));
            let frame = npdu_frame(client_vmac(1), npdu_len);
            group.bench_function(BenchmarkId::from_parameter(&parameter), |b| {
                b.iter(|| rt.block_on(unicast_round(&mut clients, &frame)));
            });
            group.finish();

            let mut group = c.benchmark_group("sc_hub_relay_unicast_ring");
            group.throughput(Throughput::Elements(count as u64));
            let frames: Vec<Bytes> = (0..count)
                .map(|index| npdu_frame(client_vmac((index + 1) % count), npdu_len))
                .collect();
            group.bench_function(BenchmarkId::from_parameter(&parameter), |b| {
                b.iter(|| rt.block_on(ring_round(&mut clients, &frames)));
            });
            group.finish();

            let mut group = c.benchmark_group("sc_hub_relay_broadcast");
            group.throughput(Throughput::Elements(count as u64 - 1));
            let frame = npdu_frame(BROADCAST_VMAC, npdu_len);
            group.bench_function(BenchmarkId::from_parameter(&parameter), |b| {
                b.iter(|| rt.block_on(broadcast_round(&mut clients, &frame)));
            });
            group.finish();
        }

        rt.block_on(async {
            drop(clients);
            hub.stop().await;
        });
    }
}

criterion_group!(benches, bench_sc_hub_relay);
criterion_main!(benches);
