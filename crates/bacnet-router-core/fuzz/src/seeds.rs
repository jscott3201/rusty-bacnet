//! The seed inputs in `seeds/<target>/`: every file replayed through its
//! target's check, and the generated ones built here.
//!
//! A seed whose name is a 40-digit hexadecimal hash was harvested once from
//! the NPDUs the `bacnet-npdu` and `bacnet-router-core` tests decode
//! ([`write_harvested`]): for `router_engine`, one received on two ports of
//! the [`three_ports`] router ([`harvested`] lays it out); for
//! `router_message_decode`, a network message's payload. Each was kept as
//! libFuzzer's merge picked it. Every
//! other seed is built below from the scenarios of the crate's tests, and
//! [`generated_seeds_are_saved`] holds the files to what this module builds:
//! `SEEDS_WRITE=1 cargo test` writes them again. A minimized failing input
//! saved under `seeds/<target>/` is replayed like any other seed.

use std::fs;
use std::path::{Path, PathBuf};

use bacnet_router_core::message::{Networks, RoutingEntries};
use bacnet_router_core::npdu::{Address, NetworkMessageType, Npdu};

use crate::script::{Config, PortSpec, Step, Timed};

fn directory(target: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("seeds")
        .join(target)
}

/// One generated seed: its target, file name and octets.
struct Seed {
    target: &'static str,
    name: &'static str,
    octets: Vec<u8>,
}

/// A B/IP-like port on network 1, an MS/TP-like one on network 2 and a
/// B/IPv6-like one on network 3, all at the standard limit, with the
/// options and host refusals given.
fn three_ports(options: u8, refusals: u8) -> Config {
    let port = |network: u16, mac: &[u8], isolated: bool| PortSpec {
        network,
        mac: mac.to_vec(),
        unicast: 1497 - 64,
        broadcast: 1497 - 64,
        isolated,
    };
    let isolated = options & 0x80 != 0;
    Config {
        ports: vec![
            port(1, &[192, 0, 2, 1, 0xBA, 0xC0], isolated),
            port(2, &[1], isolated),
            port(3, &[0x21, 0x22, 0x23], false),
        ],
        options: options & 0x7F,
        cap: 6,
        refusals,
    }
}

/// A config and steps, laid out as one input.
fn script(config: &Config, steps: &[Timed<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    config.encode(&mut out);
    for step in steps {
        step.encode(&mut out);
    }
    out
}

/// `step` after `time` tenths of a second, with no refusals.
fn at(time: u8, step: Step<'_>) -> Timed<'_> {
    Timed {
        time,
        refusals: 0,
        why: 0,
        step,
    }
}

/// `step` a tenth of a second later, its first send refused as too long.
fn refused(step: Step<'_>) -> Timed<'_> {
    Timed {
        time: 1,
        refusals: 0x01,
        why: 1,
        step,
    }
}

/// `npdu` arriving on `port` from `source`.
fn receive<'a>(port: u8, source: &'a [u8], npdu: &'a [u8]) -> Step<'a> {
    Step::Receive {
        port,
        source,
        link_group: false,
        npdu,
    }
}

fn encoded(npdu: &Npdu<'_>) -> Vec<u8> {
    let mut wire = vec![0u8; npdu.encoded_len()];
    let length = npdu.encode_into(&mut wire).expect("a valid NPDU");
    wire.truncate(length);
    wire
}

fn message(kind: NetworkMessageType, data: &[u8]) -> Vec<u8> {
    encoded(&Npdu::message(kind, data))
}

fn networks(list: &[u16]) -> Vec<u8> {
    let mut data = vec![0u8; list.len() * 2];
    Networks::write(list.iter().copied(), &mut data).unwrap();
    data
}

fn table(entries: &[(u16, u8)]) -> Vec<u8> {
    let mut data = vec![0u8; 1 + entries.len() * RoutingEntries::<'static>::ENTRY_LEN];
    RoutingEntries::write(entries.iter().copied(), &mut data).unwrap();
    data
}

/// A confirmed request for `mac` on `network`.
fn request_for(network: u16, mac: &[u8]) -> Vec<u8> {
    let mut npdu = Npdu::apdu(&[
        0x00, 0x05, 0x01, 0x0C, 0x0C, 0x02, 0x00, 0x00, 0x08, 0x19, 0x55,
    ]);
    npdu.destination = Some(Address { network, mac });
    npdu.expecting_reply = true;
    encoded(&npdu)
}

/// A Who-Is for every node on `network`, or everywhere for 0xFFFF.
fn who_is_on(network: u16) -> Vec<u8> {
    let mut npdu = Npdu::apdu(&[0x10, 0x08]);
    npdu.destination = Some(Address { network, mac: &[] });
    encoded(&npdu)
}

/// A harvested NPDU as a `router_engine` input: received on port 0 from a
/// B/IP node and on port 1 from MS/TP station 7, then a sweep.
pub(crate) fn harvested(npdu: &[u8]) -> Vec<u8> {
    let node = [192, 0, 2, 9, 0xBA, 0xC0];
    script(
        &three_ports(0, 0),
        &[
            at(1, receive(0, &node, npdu)),
            at(1, receive(1, &[7], npdu)),
            at(250, Step::Deadline),
        ],
    )
}

fn message_seeds() -> Vec<Seed> {
    let seed = |name, octets: Vec<u8>| Seed {
        target: "router_message_decode",
        name,
        octets,
    };
    vec![
        seed("empty", vec![]),
        seed("network-1", vec![0x00, 0x01]),
        seed("networks-3", networks(&[1, 2, 0xFFFE])),
        seed("network-and-octet", vec![0x00, 0x09, 0x05]),
        seed("table-query", table(&[])),
        seed("table-two-entries", table(&[(10, 1), (11, 0)])),
        seed(
            "table-port-info",
            vec![
                0x02, 0x00, 0x0A, 0x01, 0x03, 0xAA, 0xBB, 0xCC, 0x00, 0x0B, 0x02, 0x00,
            ],
        ),
        seed("table-cut-short", vec![0x02, 0x00, 0x0A, 0x01, 0x00, 0x00]),
        seed("reject", vec![0x01, 0x00, 0x09]),
    ]
}

fn engine_seeds() -> Vec<Seed> {
    let node = [192, 0, 2, 9, 0xBA, 0xC0];
    let next_router = [7];
    let i_am = message(
        NetworkMessageType::I_AM_ROUTER_TO_NETWORK,
        &networks(&[10, 11]),
    );
    let apdu_for_10 = request_for(10, &[5]);
    let apdu_for_77 = request_for(77, &[5]);
    let reject_10 = message(
        NetworkMessageType::REJECT_MESSAGE_TO_NETWORK,
        &[1, 0x00, 0x0A],
    );
    let who_is_router = message(NetworkMessageType::WHO_IS_ROUTER_TO_NETWORK, &[]);
    let who_is_router_10 = message(NetworkMessageType::WHO_IS_ROUTER_TO_NETWORK, &[0x00, 0x0A]);
    let busy = message(NetworkMessageType::ROUTER_BUSY_TO_NETWORK, &networks(&[10]));
    let available = message(NetworkMessageType::ROUTER_AVAILABLE_TO_NETWORK, &[]);
    let query = message(NetworkMessageType::INITIALIZE_ROUTING_TABLE, &table(&[]));
    let update = message(
        NetworkMessageType::INITIALIZE_ROUTING_TABLE,
        &table(&[(20, 3), (10, 0)]),
    );
    let ack = message(
        NetworkMessageType::INITIALIZE_ROUTING_TABLE_ACK,
        &table(&[(30, 1), (31, 2)]),
    );
    let could_be = message(
        NetworkMessageType::I_COULD_BE_ROUTER_TO_NETWORK,
        &[0x00, 0x28, 0x05],
    );
    let what_is = message(NetworkMessageType::WHAT_IS_NETWORK_NUMBER, &[]);
    let number_is = message(NetworkMessageType::NETWORK_NUMBER_IS, &[0x00, 0x02, 0x01]);
    let global = who_is_on(0xFFFF);
    let remote_broadcast = who_is_on(2);
    let mut long_dadr = vec![0x01, 0x24, 0x00, 0x0A, 19];
    long_dadr.extend([0x44; 19]);
    long_dadr.extend_from_slice(&[0xFF, 0x00, 0x05, 0x01, 0x0C]);
    let proprietary = {
        let mut npdu = Npdu::message(NetworkMessageType::from_raw(0x80), &[0xDE, 0xAD]);
        npdu.vendor_id = Some(260);
        npdu.destination = Some(Address {
            network: 10,
            mac: &[5],
        });
        encoded(&npdu)
    };

    let seed = |name, octets: Vec<u8>| Seed {
        target: "router_engine",
        name,
        octets,
    };
    vec![
        seed("start", script(&three_ports(0, 0), &[at(0, Step::Start)])),
        seed(
            "learn-route-reject-purge",
            script(
                &three_ports(0, 0),
                &[
                    at(1, receive(1, &next_router, &i_am)),
                    at(1, receive(0, &node, &apdu_for_10)),
                    at(1, receive(1, &next_router, &reject_10)),
                    at(250, Step::Deadline),
                    at(250, Step::Deadline),
                    at(250, Step::Deadline),
                ],
            ),
        ),
        seed(
            "search-unknown-network",
            script(
                &three_ports(0, 0),
                &[
                    at(1, receive(0, &node, &apdu_for_77)),
                    at(1, receive(2, &[0x31, 0x32, 0x33], &who_is_router)),
                    at(1, receive(0, &node, &who_is_router_10)),
                ],
            ),
        ),
        seed(
            "routing-table",
            script(
                &three_ports(0x10, 0),
                &[
                    at(1, receive(0, &node, &query)),
                    at(1, receive(2, &[0x31, 0x32, 0x33], &update)),
                    at(1, receive(1, &next_router, &ack)),
                    at(1, receive(1, &next_router, &could_be)),
                ],
            ),
        ),
        seed(
            "flow-control",
            script(
                &three_ports(0x04, 0),
                &[
                    at(1, receive(1, &next_router, &i_am)),
                    at(1, receive(1, &next_router, &busy)),
                    at(1, receive(0, &node, &apdu_for_10)),
                    at(1, receive(1, &next_router, &available)),
                ],
            ),
        ),
        seed(
            "broadcasts-and-numbers",
            script(
                &three_ports(0x08, 0),
                &[
                    at(
                        1,
                        Step::Receive {
                            port: 0,
                            source: &node,
                            link_group: true,
                            npdu: &global,
                        },
                    ),
                    at(1, receive(0, &node, &remote_broadcast)),
                    at(1, receive(1, &[9], &what_is)),
                    at(1, receive(1, &[9], &number_is)),
                    at(1, receive(0, &node, &long_dadr)),
                    at(1, receive(1, &next_router, &i_am)),
                    at(1, receive(0, &node, &proprietary)),
                ],
            ),
        ),
        seed(
            "originate",
            script(
                &three_ports(0, 0),
                &[
                    at(
                        1,
                        Step::Originate {
                            dnet: 2,
                            dadr: &[9],
                            apdu: &[0x00, 0x05, 0x01, 0x0C],
                            flags: 0x01,
                        },
                    ),
                    at(
                        1,
                        Step::Originate {
                            dnet: 0xFFFF,
                            dadr: &[],
                            apdu: &[0x10, 0x08],
                            flags: 0x08 | 0x10,
                        },
                    ),
                ],
            ),
        ),
        // Onto a directly attached network the DADR is the link
        // destination; one past the longest MAC once went out as a unicast
        // to no one (#2851).
        seed(
            "regression-originate-19-octet-direct-dadr",
            script(
                &three_ports(0, 0),
                &[at(
                    1,
                    Step::Originate {
                        dnet: 2,
                        dadr: &[9; 19],
                        apdu: &[0x00, 0x05, 0x01, 0x0C],
                        flags: 0x01,
                    },
                )],
            ),
        ),
        seed(
            "congestion",
            script(
                &three_ports(0x20, 0),
                &[
                    at(1, receive(1, &next_router, &i_am)),
                    at(
                        1,
                        Step::Backlog {
                            port: 0,
                            queued: 8,
                            capacity: 8,
                        },
                    ),
                    at(
                        30,
                        Step::Backlog {
                            port: 0,
                            queued: 8,
                            capacity: 8,
                        },
                    ),
                    at(
                        1,
                        Step::Backlog {
                            port: 0,
                            queued: 1,
                            capacity: 8,
                        },
                    ),
                ],
            ),
        ),
        seed(
            "refusals-and-limits",
            script(
                &three_ports(0, 0),
                &[
                    at(1, receive(1, &next_router, &i_am)),
                    refused(receive(0, &node, &apdu_for_10)),
                    at(1, Step::RefusedLater),
                    at(
                        1,
                        Step::Limits {
                            port: 1,
                            unicast: 64,
                            broadcast: 64,
                        },
                    ),
                    at(1, receive(0, &node, &apdu_for_10)),
                ],
            ),
        ),
        seed(
            "hardened-isolated",
            script(
                &three_ports(0x80 | 0x08 | 0x02 | 0x01, 0x04),
                &[
                    at(1, receive(1, &next_router, &i_am)),
                    at(1, receive(0, &[0x42; 6], &i_am)),
                    at(1, receive(0, &[0x42; 6], &i_am)),
                    at(STEP_BACK_TIME, receive(2, &[0x31, 0x32, 0x33], &update)),
                    at(1, receive(0, &node, &apdu_for_10)),
                ],
            ),
        ),
    ]
}

/// A step that goes back in time.
const STEP_BACK_TIME: u8 = crate::script::STEP_BACK;

fn generated() -> Vec<Seed> {
    let mut seeds = message_seeds();
    seeds.extend(engine_seeds());
    seeds
}

#[test]
fn generated_seeds_are_saved() {
    let write = std::env::var_os("SEEDS_WRITE").is_some();
    for seed in generated() {
        let path = directory(seed.target).join(seed.name);
        if write {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, &seed.octets).unwrap();
        }
        let saved = fs::read(&path).unwrap_or_else(|error| {
            panic!(
                "{}: {error}; SEEDS_WRITE=1 cargo test writes it",
                path.display()
            )
        });
        assert_eq!(saved, seed.octets, "{} is stale", path.display());
    }
}

/// With `HARVEST` naming a directory, lays out each NPDU in its `npdu/` as
/// a `router_engine` input ([`harvested`]) in its `engine/`, and a network
/// message's payload in its `message/`, for libFuzzer to merge into the
/// seeds: how the hash-named seeds were made. Without `HARVEST` it does
/// nothing.
#[test]
fn write_harvested() {
    let Some(harvest) = std::env::var_os("HARVEST") else {
        return;
    };
    let harvest = PathBuf::from(harvest);
    fs::create_dir_all(harvest.join("engine")).unwrap();
    fs::create_dir_all(harvest.join("message")).unwrap();
    for entry in fs::read_dir(harvest.join("npdu")).unwrap() {
        let path = entry.unwrap().path();
        let npdu = fs::read(&path).unwrap();
        let name = path.file_name().unwrap();
        fs::write(harvest.join("engine").join(name), harvested(&npdu)).unwrap();
        if let Ok(decoded) = Npdu::decode(&npdu)
            && decoded.message_type.is_some()
        {
            fs::write(harvest.join("message").join(name), decoded.payload).unwrap();
        }
    }
}

/// A script reads back as the steps it was built from.
#[test]
fn scripts_read_as_written() {
    use crate::script::Reader;
    let config = three_ports(0x25, 0x41);
    let steps = [
        at(3, receive(1, &[7], &[0x01, 0x00, 0x10, 0x08])),
        at(0, Step::Deadline),
        at(
            9,
            Step::Originate {
                dnet: 5,
                dadr: &[1, 2],
                apdu: &[0x10],
                flags: 0x0B,
            },
        ),
        at(1, Step::Start),
        at(1, Step::RefusedLater),
    ];
    let octets = script(&config, &steps);
    let mut reader = Reader::new(&octets);
    assert_eq!(Config::read(&mut reader), config);
    for step in steps {
        assert_eq!(Timed::read(&mut reader), step);
    }
    assert!(reader.is_empty());
}

/// Every seed file, generated or not, runs its target's check clean.
#[test]
fn every_seed_passes() {
    for (target, check) in [
        ("router_message_decode", crate::message::check as fn(&[u8])),
        ("router_engine", crate::engine::check),
    ] {
        let mut replayed = 0;
        for entry in fs::read_dir(directory(target)).expect("the seeds directory") {
            let path = entry.expect("a directory entry").path();
            check(&fs::read(&path).expect("a seed input"));
            replayed += 1;
        }
        assert!(replayed > 0, "no seeds for {target}");
    }
}
