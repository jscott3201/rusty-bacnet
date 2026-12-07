//! The seed inputs in `seeds/<target>/`: every file replayed through its
//! target's check, and the generated ones built here.
//!
//! A seed whose name is a 40-digit hexadecimal hash was harvested once: a
//! message or frame the transport's own tests decode (`decode_sc_message`
//! for `sc_bvlc_decode`, `decode_ethernet_frame` for
//! `ethernet_llc_decode`), kept as libFuzzer's merge picked it. Every other
//! seed is built below from the vectors of those tests, one or more for
//! each function's valid shape and for each refusal, and
//! [`generated_seeds_are_saved`] holds the files to what this module builds:
//! `SEEDS_WRITE=1 cargo test` writes them again. A minimized failing input
//! saved under `seeds/<target>/` is replayed like any other seed.

use std::fs;
use std::path::{Path, PathBuf};

use bacnet_transport::ethernet::encode_ethernet_frame;
use bytes::BytesMut;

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

const SOURCE: [u8; 6] = [0x92, 0x7B, 0xF7, 0x1A, 0x96, 0xA2];
const DESTINATION: [u8; 6] = [0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F];

/// A message: function, control octet, message ID 0x2233, then `rest`.
fn sc(function: u8, control: u8, rest: &[&[u8]]) -> Vec<u8> {
    let mut wire = vec![function, control, 0x22, 0x33];
    for part in rest {
        wire.extend_from_slice(part);
    }
    wire
}

/// A Connect payload: VMAC, UUID, then the two limits.
fn connect_payload(vmac: [u8; 6], uuid: [u8; 16], limits: [u8; 4]) -> Vec<u8> {
    let mut payload = vmac.to_vec();
    payload.extend_from_slice(&uuid);
    payload.extend_from_slice(&limits);
    payload
}

fn sc_seeds() -> Vec<Seed> {
    let connect = connect_payload([0x22; 6], [0x33; 16], [0x20, 0x00, 0x10, 0x00]);
    let nil_uuid = connect_payload([0x22; 6], [0; 16], [0x20, 0x00, 0x10, 0x00]);
    let zero_limit = connect_payload([0x22; 6], [0x33; 16], [0x20, 0x00, 0x00, 0x00]);
    let broadcast_vmac = connect_payload([0xFF; 6], [0x33; 16], [0x20, 0x00, 0x10, 0x00]);
    let who_is = [0x01, 0x20, 0xFF, 0xFF, 0x00, 0xFF, 0x10, 0x08];
    let mut too_many = vec![0x81; 64];
    too_many.push(0x01);
    let seed = |name, octets| Seed {
        target: "sc_bvlc_decode",
        name,
        octets,
    };
    vec![
        seed("short", vec![0x01, 0x00, 0x00]),
        seed("reserved-control", sc(0x01, 0x10, &[])),
        seed("truncated-vmac", sc(0x01, 0x0C, &[&SOURCE, &[1, 2, 3]])),
        seed("npdu-relayed", sc(0x01, 0x08, &[&SOURCE, &who_is])),
        seed(
            "npdu-unicast",
            sc(0x01, 0x0C, &[&SOURCE, &DESTINATION, &who_is]),
        ),
        seed(
            "npdu-broadcast",
            sc(0x01, 0x0C, &[&SOURCE, &[0xFF; 6], &who_is]),
        ),
        seed("npdu-no-source", sc(0x01, 0x00, &[&who_is])),
        seed("npdu-empty", sc(0x01, 0x08, &[&SOURCE])),
        seed(
            "npdu-options",
            sc(
                0x01,
                0x07,
                &[
                    &DESTINATION,
                    &[0xBF, 0x00, 0x07, 0x02, 0x2B, 0xBA, 0xC5, 0xEC, 0xC0, 0x99],
                    &[0x3F, 0x00, 0x03, 0x03, 0x09, 0x39],
                    &[0x01],
                    &[0x01, 0x04, 0x00],
                ],
            ),
        ),
        seed("option-type-zero", sc(0x01, 0x02, &[&[0x00]])),
        seed("option-length-cut", sc(0x01, 0x02, &[&[0x21, 0x00]])),
        seed(
            "option-data-cut",
            sc(0x01, 0x02, &[&[0x21, 0x00, 0x03, 0xAA]]),
        ),
        seed("option-chain-unended", sc(0x01, 0x02, &[&[0x81]])),
        seed("options-65", sc(0x01, 0x02, &[&too_many, &who_is])),
        seed("connect-request", sc(0x06, 0x00, &[&connect])),
        seed("connect-accept", sc(0x07, 0x00, &[&connect])),
        // An even message ID, kept: a reply to no request of ours.
        seed("connect-accept-other-id", {
            let mut wire = sc(0x07, 0x00, &[&connect]);
            wire[3] = 0x34;
            wire
        }),
        seed(
            "connect-accept-options",
            sc(0x07, 0x02, &[&[0x9E, 0x3E, 0x00, 0x00], &connect]),
        ),
        seed(
            "connect-must-understand",
            sc(0x06, 0x02, &[&[0x5E], &connect]),
        ),
        seed(
            "connect-first-marker",
            sc(0x06, 0x02, &[&[0x9E, 0xFE, 0x00, 0x00, 0x5D], &connect]),
        ),
        seed("connect-source", sc(0x06, 0x08, &[&[0x44; 6], &connect])),
        seed("connect-data-options", sc(0x07, 0x01, &[&[0x1E], &connect])),
        seed("connect-empty", sc(0x07, 0x00, &[])),
        seed("connect-short", sc(0x07, 0x00, &[&connect[..20]])),
        seed("connect-long", sc(0x07, 0x00, &[&connect, &[0]])),
        seed("connect-nil-uuid", sc(0x07, 0x00, &[&nil_uuid])),
        seed("connect-zero-limit", sc(0x07, 0x00, &[&zero_limit])),
        seed("connect-broadcast-vmac", sc(0x07, 0x00, &[&broadcast_vmac])),
        seed("heartbeat-request", sc(0x0A, 0x00, &[])),
        seed("heartbeat-ack", sc(0x0B, 0x00, &[])),
        seed("disconnect-request", sc(0x08, 0x00, &[])),
        seed("disconnect-ack", sc(0x09, 0x00, &[])),
        seed(
            "heartbeat-must-understand",
            sc(0x0A, 0x02, &[&[0xFE, 0x00, 0x00, 0x1E]]),
        ),
        seed("heartbeat-payload", sc(0x0A, 0x00, &[&[0xAA]])),
        seed("disconnect-source", sc(0x08, 0x08, &[&SOURCE])),
        seed("result-ack", sc(0x00, 0x00, &[&[0x06, 0x00]])),
        seed(
            "result-nak-npdu",
            sc(
                0x00,
                0x08,
                &[
                    &SOURCE,
                    &[0x01, 0x01, 0x00, 0x00, 0x07, 0x00, 0x2E],
                    b"busy",
                ],
            ),
        ),
        seed(
            "result-nak-resolution",
            sc(
                0x00,
                0x08,
                &[&SOURCE, &[0x02, 0x01, 0x00, 0x00, 0x07, 0x00, 0x2E]],
            ),
        ),
        seed(
            "result-nak-connect",
            sc(0x00, 0x00, &[&[0x06, 0x01, 0x5E, 0x00, 0x07, 0x00, 0x92]]),
        ),
        seed(
            "result-nak-details-not-utf8",
            sc(
                0x00,
                0x00,
                &[&[0x01, 0x01, 0x00, 0x00, 0x07, 0x00, 0x2E, 0xFF]],
            ),
        ),
        seed(
            "result-ack-trailing",
            sc(0x00, 0x00, &[&[0x06, 0x00, 0x00]]),
        ),
        seed("result-unknown-code", sc(0x00, 0x00, &[&[0x06, 0x02]])),
        seed("result-short", sc(0x00, 0x00, &[&[0x06]])),
        seed(
            "result-data-options",
            sc(0x00, 0x01, &[&[0x01], &[0x06, 0x00]]),
        ),
        seed(
            "advertisement",
            sc(
                0x04,
                0x08,
                &[&SOURCE, &[0x01, 0x01, 0x05, 0xC9, 0x05, 0xC9]],
            ),
        ),
        seed(
            "advertisement-status-3",
            sc(
                0x04,
                0x08,
                &[&SOURCE, &[0x03, 0x00, 0x05, 0xC9, 0x05, 0xC9]],
            ),
        ),
        seed("advertisement-short", sc(0x04, 0x00, &[&[0x01, 0x01]])),
        seed("advertisement-solicitation", sc(0x05, 0x08, &[&SOURCE])),
        seed(
            "advertisement-solicitation-payload",
            sc(0x05, 0x00, &[&[1]]),
        ),
        seed("address-resolution", sc(0x02, 0x04, &[&DESTINATION])),
        seed(
            "address-resolution-ack",
            sc(
                0x03,
                0x08,
                &[
                    &SOURCE,
                    b"wss://hub.example:4443/sc WSS://[2001:db8::1]?x#y",
                ],
            ),
        ),
        seed("address-resolution-ack-empty", sc(0x03, 0x08, &[&SOURCE])),
        seed(
            "address-resolution-ack-doubled-space",
            sc(0x03, 0x00, &[b"wss://a  wss://b"]),
        ),
        seed(
            "address-resolution-ack-no-host",
            sc(0x03, 0x00, &[b"wss:///path"]),
        ),
        seed(
            "address-resolution-ack-not-utf8",
            sc(0x03, 0x00, &[b"wss://a\xC0"]),
        ),
        seed(
            "proprietary",
            sc(0x0C, 0x08, &[&SOURCE, &[0x01, 0x04, 0x07, 0xAA, 0xBB]]),
        ),
        seed("proprietary-short", sc(0x0C, 0x00, &[&[0x01, 0x04]])),
        seed("unknown-function", sc(0x0D, 0x00, &[&[1, 2, 3]])),
    ]
}

fn frame(destination: [u8; 6], source: [u8; 6], length: u16, llc: &[u8]) -> Vec<u8> {
    let mut wire = destination.to_vec();
    wire.extend_from_slice(&source);
    wire.extend_from_slice(&length.to_be_bytes());
    wire.extend_from_slice(llc);
    wire
}

fn ethernet_seeds() -> Vec<Seed> {
    let local = [0x00, 0x11, 0x22, 0x33, 0x44, 0x55];
    let remote = [0x02, 0x00, 0x00, 0x00, 0x00, 0x01];
    let encoded = |npdu: &[u8]| {
        let mut wire = BytesMut::new();
        encode_ethernet_frame(&mut wire, &[0xFF; 6], &local, npdu);
        wire.to_vec()
    };
    let mut longest = vec![0x82, 0x82, 0x03];
    longest.resize(1500, 0x5A);
    let seed = |name, octets| Seed {
        target: "ethernet_llc_decode",
        name,
        octets,
    };
    vec![
        seed("ui-padded", encoded(&[0x01, 0x00, 0xAA, 0xBB])),
        seed("ui-unpadded", encoded(&[0xBB; 50])),
        seed("ui-1500", frame(local, remote, 1500, &longest)),
        seed(
            "xid-command",
            frame(local, remote, 6, &[0x82, 0x82, 0xAF, 0x81, 0x01, 0x01]),
        ),
        seed(
            "test-command",
            frame(local, remote, 8, &[0x82, 0x82, 0xE3, 1, 2, 3, 4, 5]),
        ),
        // Padded to 60 octets, which the echo leaves out (#2851).
        seed("test-command-padded", {
            let mut wire = frame(local, remote, 7, &[0x82, 0x82, 0xE3, 1, 2, 3, 4]);
            wire.resize(60, 0xA5);
            wire
        }),
        // A length field of 47 in 60 octets: not answered.
        seed("test-command-short", {
            let mut wire = frame(local, remote, 47, &[0x82, 0x82, 0xE3, 1, 2, 3, 4]);
            wire.resize(60, 0xA5);
            wire
        }),
        seed(
            "group-source",
            frame(
                local,
                [0x01, 0x00, 0x5E, 0, 0, 1],
                5,
                &[0x82, 0x82, 0x03, 1, 0],
            ),
        ),
        seed(
            "ethertype",
            frame(local, remote, 0x0800, &[0x45, 0x00, 0x00]),
        ),
        seed("length-1501", frame(local, remote, 1501, &longest)),
        seed("length-2", frame(local, remote, 2, &[0x82, 0x82, 0x03])),
        seed(
            "wrong-dsap",
            frame(local, remote, 4, &[0x0B, 0x82, 0x03, 0x00]),
        ),
        seed(
            "wrong-ssap",
            frame(local, remote, 4, &[0x82, 0x83, 0x03, 0x00]),
        ),
        seed(
            "truncated-payload",
            frame(local, remote, 0xFF, &[0x82, 0x82, 0x03]),
        ),
        seed("short", vec![0xFF; 16]),
    ]
}

fn generated() -> Vec<Seed> {
    let mut seeds = sc_seeds();
    seeds.extend(ethernet_seeds());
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

/// The generated BACnet/SC seeds reach every check's refusal and every
/// function's acceptance, so each starts from a covered path.
#[test]
fn generated_seeds_reach_every_check() {
    use crate::admission::{Check, expected};
    use bacnet_sc_codec::{ScFunction, decode_sc_message};
    let mut refused = Vec::new();
    let mut accepted = Vec::new();
    for seed in sc_seeds() {
        let Ok(msg) = decode_sc_message(&bytes::Bytes::copy_from_slice(&seed.octets)) else {
            continue;
        };
        match expected(&msg) {
            Some((check, _)) => refused.push(check),
            None => accepted.push(msg.function),
        }
    }
    for check in [
        Check::Control,
        Check::Connect,
        Check::Advertisement,
        Check::AddressResolution,
        Check::Proprietary,
    ] {
        assert!(refused.contains(&check), "nothing refused by {check:?}");
    }
    for raw in 0x00..=0x0D {
        let function = ScFunction::from_raw(raw);
        assert!(accepted.contains(&function), "no valid {function:?}");
    }
}

/// Every seed file, generated or not, runs its target's check clean.
#[test]
fn every_seed_passes() {
    for (target, check) in [
        ("sc_bvlc_decode", crate::sc::check as fn(&[u8])),
        ("ethernet_llc_decode", crate::ethernet::check),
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
