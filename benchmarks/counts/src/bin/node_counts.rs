//! The round trips of `counts` between two nodes (#2617): the client of one
//! `Node` asks the server of another, both on B/IP loopback in
//! one process. `node-rp`, `node-wp` and `node-rpm` send what `counts`'s
//! `rp`, `wp` and `rpm` send (ReadProperty of AI 1's present value,
//! WriteProperty of 72.5 to AO 1 at priority 16, ReadPropertyMultiple of
//! the present values of AI 1 to 10) to the same object set, and check the
//! same values, so a node row less its standalone row is what the node's
//! path costs.
//!
//! Both nodes have a Device (`NodeBuilder::device`): a device that asks and
//! answers on one address. The client node asks through its seated client
//! (`Node::client`), with the standalone client's APDU timeout (2 s) and
//! retries (3), and serves with the read-only server. The server node runs
//! a full `BACnetServer` (`NodeBuilder::server`) from
//! `BACnetServer::generic_builder()`, which has no policy and so lets a peer
//! write, as `counts`'s standalone server does, and serves
//! `setup::benchmark_db`, built before anything else as `setup::bip_server`
//! builds it, so the maps the sessions and servers make can't shift its
//! hash-map keys.
//!
//! `node-counts <node-rp|node-wp|node-rpm> <ct|mt> <n>` runs as `counts`
//! does: 200 warm-up requests, the value oracle, `n` counted requests, the
//! oracle again, and the counted loop's allocator totals. It is built only
//! with the package's `node` feature.
//!
//! The requests, the loop and the oracle below are a copy of `counts.rs`'s.
//! `counts.rs` keeps its own, unchanged: moving those items into a module
//! both binaries share changed the code fat LTO gives four functions of the
//! stack in `counts` (one of them on the server's WriteProperty path;
//! measured on macOS arm64), which could have moved the standalone rows'
//! counts. Fold the two copies together when `counts.rs` next changes for
//! its own sake.

use std::net::Ipv4Addr;

use bacnet_client::client::BACnetClient;
use bacnet_counts::{AllocSnapshot, CountingAlloc, WARMUP, parse_n, report, setup, usage_exit};
use bacnet_endpoint::link::BipLink;
use bacnet_endpoint::{DeviceIdentity, Node, RequestSettings, read_only_server};
use bacnet_endpoint_core::seat::{ClientSeatCounters, ServerSeatCounters};
use bacnet_server::server::BACnetServer;
use bacnet_services::rpm::ReadPropertyMultipleACK;
use bacnet_transport::bip::BipTransport;
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

const USAGE: &str = "node-counts <node-rp|node-wp|node-rpm> <ct|mt> <n>";

/// The client node's device instance (the server node's is
/// [`setup::DEVICE_INSTANCE`]).
const CLIENT_DEVICE_INSTANCE: u32 = 1235;

#[derive(Clone, Copy, PartialEq)]
enum Workload {
    Rp,
    Wp,
    Rpm,
}

/// What each request sends, built once outside the loop.
struct Requests {
    mac: Vec<u8>,
    ai1: ObjectIdentifier,
    ao1: ObjectIdentifier,
    /// 72.5 as an application-tagged REAL.
    write_value: Vec<u8>,
    rpm_specs: Vec<ReadAccessSpecification>,
}

fn real(value: f32) -> Vec<u8> {
    let mut buf = bytes::BytesMut::new();
    bacnet_encoding::primitives::encode_app_real(&mut buf, value);
    buf.to_vec()
}

fn analog_input(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance).expect("valid AI identifier")
}

/// Runs `n` requests of `workload`, each arm with its own loop so a
/// request's future is exactly the client call's.
async fn run(client: &BACnetClient<BipTransport>, workload: Workload, r: &Requests, n: u64) {
    let pv = PropertyIdentifier::PRESENT_VALUE;
    match workload {
        Workload::Rp => {
            for _ in 0..n {
                client
                    .read_property(&r.mac, r.ai1, pv, None)
                    .await
                    .expect("ReadProperty");
            }
        }
        Workload::Wp => {
            for _ in 0..n {
                client
                    .write_property(&r.mac, r.ao1, pv, None, r.write_value.clone(), Some(16))
                    .await
                    .expect("WriteProperty");
            }
        }
        Workload::Rpm => {
            for _ in 0..n {
                client
                    .read_property_multiple(&r.mac, r.rpm_specs.clone())
                    .await
                    .expect("ReadPropertyMultiple");
            }
        }
    }
}

/// The value oracle: reads back what the workload reads or wrote and checks
/// identity and value. Runs outside the counted loop.
async fn verify(client: &BACnetClient<BipTransport>, workload: Workload, r: &Requests) {
    let pv = PropertyIdentifier::PRESENT_VALUE;
    match workload {
        Workload::Rp | Workload::Wp => {
            let (object, expected) = if workload == Workload::Rp {
                (r.ai1, real(21.0))
            } else {
                (r.ao1, r.write_value.clone())
            };
            let ack = client
                .read_property(&r.mac, object, pv, None)
                .await
                .expect("oracle ReadProperty");
            assert_eq!(ack.object_identifier, object);
            assert_eq!(ack.property_identifier, pv);
            assert_eq!(ack.property_array_index, None);
            assert_eq!(ack.property_value, expected);
        }
        Workload::Rpm => {
            let ack: ReadPropertyMultipleACK = client
                .read_property_multiple(&r.mac, r.rpm_specs.clone())
                .await
                .expect("oracle ReadPropertyMultiple");
            assert_eq!(ack.list_of_read_access_results.len(), 10);
            for (i, result) in (1..=10).zip(&ack.list_of_read_access_results) {
                assert_eq!(result.object_identifier, analog_input(i));
                let [element] = result.list_of_results.as_slice() else {
                    panic!(
                        "AI {i}: expected one result, got {:?}",
                        result.list_of_results
                    );
                };
                assert_eq!(element.property_identifier, pv);
                assert_eq!(element.property_array_index, None);
                assert_eq!(element.error, None);
                // A slice on both sides: the value is a Vec before #2918
                // and Bytes after, and this harness builds against both.
                assert_eq!(
                    element.property_value.as_deref(),
                    Some(&real(20.0 + i as f32)[..])
                );
            }
        }
    }
}

/// The server node: a node with a Device on 127.0.0.1, ephemeral port,
/// whose full server serves [`setup::benchmark_db`] and lets peers write.
async fn server_node() -> Node<BipTransport> {
    // The database before the session, as `setup::bip_server` builds it
    // before the server: with fixed hash-map keys (`bacnet_counts::hash_keys`)
    // each new map takes the next keys of its thread, so a map the session
    // or the server gains or loses can't shift the database's (#2591).
    let db = setup::benchmark_db();
    let mut node = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST))
        .database(db)
        .device(DeviceIdentity::new(setup::DEVICE_INSTANCE, 555).expect("valid identity"))
        .server(BACnetServer::generic_builder())
        .build()
        .await
        .expect("server node");
    node.start().await.expect("server node start");
    node
}

/// The client node: a node with a Device on 127.0.0.1, ephemeral port,
/// with the standalone client's APDU timeout and retries
/// (`setup::bip_client`), a stock database from its identity and the
/// read-only server.
async fn client_node() -> Node<BipTransport> {
    let requests = RequestSettings::new()
        .with_apdu_timeout(std::time::Duration::from_millis(2_000))
        .with_apdu_retries(3);
    let mut node = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST))
        .requests(requests)
        .device(DeviceIdentity::new(CLIENT_DEVICE_INSTANCE, 555).expect("valid identity"))
        .server(read_only_server())
        .build()
        .await
        .expect("client node");
    node.start().await.expect("client node start");
    node
}

/// The path oracle: each counted request reached the server node's server
/// through its seat, and each answer the client node's client through its
/// seat, with nothing dropped, so the rows measure the nodes' seats and
/// not some other way between the two. Runs outside the counted loop.
fn check_seats(
    client_node: &Node<BipTransport>,
    server_node: &Node<BipTransport>,
    (client_before, server_before): (ClientSeatCounters, ServerSeatCounters),
    n: u64,
) {
    let (client_seat, server_seat) = (
        client_node.client_seat_counters(),
        server_node.server_seat_counters(),
    );
    assert!(
        server_seat.apdus - server_before.apdus >= n,
        "the server node's seat took {} APDUs in {n} requests",
        server_seat.apdus - server_before.apdus
    );
    assert!(
        client_seat.apdus - client_before.apdus >= n,
        "the client node's seat took {} APDUs in {n} answers",
        client_seat.apdus - client_before.apdus
    );
    assert_eq!(server_seat.full_drops, server_before.full_drops);
    assert_eq!(client_seat.full_drops, client_before.full_drops);
}

fn main() {
    // Before the runtime or anything else builds a hash map.
    bacnet_counts::hash_keys::fix_from_env();
    let mut args = std::env::args().skip(1);
    let (workload, name) = match args.next().as_deref() {
        Some("node-rp") => (Workload::Rp, "node-rp"),
        Some("node-wp") => (Workload::Wp, "node-wp"),
        Some("node-rpm") => (Workload::Rpm, "node-rpm"),
        _ => usage_exit(USAGE),
    };
    let runtime_name = args.next().unwrap_or_default();
    let runtime = match runtime_name.as_str() {
        "ct" => tokio::runtime::Builder::new_current_thread(),
        "mt" => {
            let mut builder = tokio::runtime::Builder::new_multi_thread();
            builder.worker_threads(2);
            builder
        }
        _ => usage_exit(USAGE),
    }
    .enable_all()
    .build()
    .expect("Tokio runtime");
    let n = parse_n(args.next(), USAGE);

    runtime.block_on(async move {
        let mut server_node = server_node().await;
        let mut client_node = client_node().await;
        let client = client_node.client().expect("the client node's client");
        let server = server_node.server().expect("the server node's server");
        let requests = Requests {
            mac: server.local_mac().to_vec(),
            ai1: analog_input(1),
            ao1: ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, 1).expect("valid AO identifier"),
            write_value: real(72.5),
            rpm_specs: (1..=10)
                .map(|i| ReadAccessSpecification {
                    object_identifier: analog_input(i),
                    list_of_property_references: vec![PropertyReference {
                        property_identifier: PropertyIdentifier::PRESENT_VALUE,
                        property_array_index: None,
                    }],
                })
                .collect(),
        };

        run(&client, workload, &requests, WARMUP).await;
        verify(&client, workload, &requests).await;
        let seats = (
            client_node.client_seat_counters(),
            server_node.server_seat_counters(),
        );
        let start = AllocSnapshot::now();
        run(&client, workload, &requests, n).await;
        let counted = AllocSnapshot::now().since(start);
        report(name, &runtime_name, n, counted);
        check_seats(&client_node, &server_node, seats, n);
        verify(&client, workload, &requests).await;

        // A stop ends the node's client with it.
        client_node.stop().await.expect("client node stop");
        server_node.stop().await.expect("server node stop");
    });
}
