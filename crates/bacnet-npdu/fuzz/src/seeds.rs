//! The seed inputs in `seeds/npdu_decode/`: every file replayed through
//! [`check`](crate::check), and the generated ones built here.
//!
//! A seed whose name is a 40-digit hexadecimal hash was harvested once from
//! the NPDUs the `bacnet-npdu` and `bacnet-router-core` tests decode, and
//! kept as libFuzzer's merge picked it (the inputs that reach code the
//! others don't). Every other seed is built below, one per address form and
//! fault, from the layouts the crate's `tests/view.rs` uses;
//! [`generated_seeds_are_saved`] holds the files to what this module builds,
//! and `SEEDS_WRITE=1 cargo test` writes them again. A minimized failing
//! input saved under `seeds/npdu_decode/` is replayed like any other seed.

use std::fs;
use std::path::{Path, PathBuf};

use bacnet_npdu::{Address, NetworkMessageType, NetworkPriority, Npdu};

use crate::{Fault, Outcome, reference};

fn directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds/npdu_decode")
}

/// `npdu`, encoded.
fn encoded(npdu: &Npdu<'_>) -> Vec<u8> {
    let mut wire = vec![0u8; npdu.encoded_len()];
    let length = npdu.encode_into(&mut wire).expect("a valid NPDU");
    wire.truncate(length);
    wire
}

/// An NPDU with a DADR of `dlen` octets, then an SNET and SADR, as the
/// over-long address cases are laid out.
fn long_destination(dlen: u8) -> Vec<u8> {
    let mut wire = vec![0x01, 0x28, 0x00, 0x09, dlen];
    wire.extend((0..dlen).map(|octet| octet.wrapping_mul(7)));
    wire.extend_from_slice(&[0x00, 0x01, 0x01, 0x0A, 0xFF, 0x10, 0x08]);
    wire
}

/// Every generated seed: its file name and octets.
fn generated() -> Vec<(&'static str, Vec<u8>)> {
    let who_is = [0x10, 0x08];
    let request = [
        0x00, 0x05, 0x01, 0x0C, 0x0C, 0x02, 0x00, 0x00, 0x08, 0x19, 0x55,
    ];
    let bip_mac = [192, 0, 2, 9, 0xBA, 0xC0];

    let mut remote = Npdu::apdu(&request);
    remote.destination = Some(Address {
        network: 2,
        mac: &[5],
    });
    remote.expecting_reply = true;
    remote.priority = NetworkPriority::Urgent;

    let mut global = Npdu::apdu(&who_is);
    global.destination = Some(Address {
        network: 0xFFFF,
        mac: &[],
    });

    let mut remote_broadcast = Npdu::apdu(&who_is);
    remote_broadcast.destination = Some(Address {
        network: 7,
        mac: &[],
    });

    let mut relayed = Npdu::apdu(&request);
    relayed.destination = Some(Address {
        network: 9,
        mac: &[1, 2],
    });
    relayed.source = Some(Address {
        network: 3,
        mac: &bip_mac,
    });
    relayed.hop_count = 200;
    relayed.priority = NetworkPriority::LifeSafety;

    let mut proprietary = Npdu::message(NetworkMessageType::from_raw(0x80), &[0xDE, 0xAD]);
    proprietary.vendor_id = Some(260);

    let mut longest = Npdu::apdu(&who_is);
    let dadr = [0x5A; 18];
    longest.destination = Some(Address {
        network: 40,
        mac: &dadr,
    });

    let mut long_source = vec![0x01, 0x08, 0x00, 0x01, 19];
    long_source.extend([0x33; 19]);
    long_source.extend_from_slice(&who_is);

    vec![
        ("apdu-local", encoded(&Npdu::apdu(&who_is))),
        ("apdu-remote-station", encoded(&remote)),
        ("apdu-global", encoded(&global)),
        ("apdu-remote-broadcast", encoded(&remote_broadcast)),
        ("apdu-relayed", encoded(&relayed)),
        ("dadr-18-octets", encoded(&longest)),
        (
            "message-who-is-router",
            encoded(&Npdu::message(
                NetworkMessageType::WHO_IS_ROUTER_TO_NETWORK,
                &[0x00, 0x05],
            )),
        ),
        (
            "message-reject",
            encoded(&Npdu::message(
                NetworkMessageType::REJECT_MESSAGE_TO_NETWORK,
                &[0x01, 0x00, 0x09],
            )),
        ),
        ("message-proprietary", encoded(&proprietary)),
        ("reserved-control-bits", vec![0x01, 0x56, 0x10, 0x08]),
        ("dlen-19-with-source", long_destination(19)),
        ("dlen-255-with-source", long_destination(255)),
        ("slen-19", long_source),
        ("truncated-empty", vec![]),
        (
            "truncated-dadr",
            vec![0x01, 0x20, 0x03, 0xE8, 0x06, 0x01, 0x02],
        ),
        ("truncated-hop-count", vec![0x01, 0x20, 0xFF, 0xFF, 0x00]),
        ("truncated-message-type", vec![0x01, 0x80]),
        ("truncated-vendor", vec![0x01, 0x80, 0x80, 0x00]),
        ("version-2", vec![0x02, 0x00, 0x10, 0x08]),
        ("dnet-0", vec![0x01, 0x20, 0x00, 0x00, 0x00, 0xFF]),
        ("snet-ffff", vec![0x01, 0x08, 0xFF, 0xFF, 0x01, 0x05]),
        ("slen-0", vec![0x01, 0x08, 0x00, 0x01, 0x00]),
    ]
}

#[test]
fn generated_seeds_are_saved() {
    let write = std::env::var_os("SEEDS_WRITE").is_some();
    for (name, octets) in generated() {
        let path = directory().join(name);
        if write {
            fs::create_dir_all(directory()).unwrap();
            fs::write(&path, &octets).unwrap();
        }
        let saved = fs::read(&path).unwrap_or_else(|error| {
            panic!(
                "{}: {error}; SEEDS_WRITE=1 cargo test writes it",
                path.display()
            )
        });
        assert_eq!(saved, octets, "{} is stale", path.display());
    }
}

/// The generated seeds reach every outcome the reference walk names.
#[test]
fn generated_seeds_reach_every_outcome() {
    let seeds = generated();
    let outcomes: Vec<Outcome<'_>> = seeds.iter().map(|(_, octets)| reference(octets)).collect();
    let seen = |wanted: &dyn Fn(&Outcome<'_>) -> bool| outcomes.iter().any(wanted);
    assert!(seen(&|o| matches!(o, Outcome::Accepted { .. })));
    assert!(seen(&|o| matches!(
        o,
        Outcome::TooLong {
            destination: true,
            source: Some(_),
            ..
        }
    )));
    assert!(seen(&|o| matches!(
        o,
        Outcome::TooLong {
            destination: false,
            ..
        }
    )));
    for fault in [
        Fault::Truncated,
        Fault::Version,
        Fault::ReservedNetwork,
        Fault::EmptySource,
    ] {
        assert!(seen(&|o| *o == Outcome::Malformed(fault)), "{fault:?}");
    }
}

/// Every seed file, generated or not, runs the check clean.
#[test]
fn every_seed_passes() {
    let mut replayed = 0;
    for entry in fs::read_dir(directory()).expect("the seeds directory") {
        let path = entry.expect("a directory entry").path();
        crate::check(&fs::read(&path).expect("a seed input"));
        replayed += 1;
    }
    assert!(replayed > 0, "no seeds");
}
