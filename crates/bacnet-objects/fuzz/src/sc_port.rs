//! What `sc_port_restore` checks: the decode of a BACnet/SC port's stored
//! certificates and direct-connect settings
//! (`bacnet_objects::snapshot::sc_port`, #2852) from any octets. What a
//! decode hands back becomes the port's trust, once the TLS library has
//! judged the certificates, so the codec must take exactly the files a
//! save writes and nothing else.
//!
//! An input is one octet of setup and then the file. Bit 0 of the setup
//! octet writes the file's CRC-32 over its last four octets, so mutations
//! reach the rules behind the checksum; without it the octets are decoded
//! as they are.
//!
//! The oracle, for the object [`object`]:
//!
//! - nothing panics;
//! - a file that decodes is within the format's size, holds no
//!   certificate past the cap, and encodes again to the very octets it was
//!   read from: the format has one spelling of each snapshot, so no two
//!   files decode to the same trust and nothing in a file goes unread;
//! - a file that decodes is refused for any other object;
//! - a decode that succeeds allocates only the three certificates, and one
//!   that refuses at most those and its error (the crate's allocator
//!   counts, [`crate::allocations`]), and neither asks for more octets
//!   than the file holds, plus the error's few
//!   ([`crate::allocated_octets`]), so a forged length reserves nothing on
//!   either path;
//! - a snapshot that encodes decodes back equal.

use bacnet_objects::network_port::ScPortSnapshot;
use bacnet_objects::snapshot::sc_port::{MAX_LEN, decode, encode};
use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::sc_port::MAX_CERTIFICATE_PEM_OCTETS;

use crate::crc32;

/// The octets of setup before the file.
pub const SETUP_LEN: usize = 1;
/// Write the file's checksum over its last four octets.
pub const SEAL: u8 = 1 << 0;

/// The most octets a refusal's error may ask for beyond the certificates
/// read before it.
const ERROR_OCTETS: usize = 1024;

/// The Network Port the files are decoded for.
pub fn object() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap()
}

/// Another Network Port, which no file of [`object`]'s decodes for.
fn another() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 4).unwrap()
}

/// The file an input holds, sealed if its setup octet says so.
pub fn file(input: &[u8]) -> Vec<u8> {
    let Some((&setup, file)) = input.split_first() else {
        return Vec::new();
    };
    let mut file = file.to_vec();
    if setup & SEAL != 0 && file.len() >= 4 {
        let at = file.len() - 4;
        let checksum = crc32(&file[..at]);
        file[at..].copy_from_slice(&checksum.to_be_bytes());
    }
    file
}

/// Run the oracle on one input. Returns the snapshot the file decoded to,
/// for the seed tests.
pub fn check(input: &[u8]) -> Option<ScPortSnapshot> {
    let file = file(input);
    let before = (crate::allocations(), crate::allocated_octets());
    let decoded = decode(object(), &file);
    let allocated = crate::allocations() - before.0;
    let octets = crate::allocated_octets() - before.1;
    // Refused: at most the certificates read so far and the error's text.
    assert!(allocated <= 6, "a decode allocated {allocated} times");
    assert!(
        octets <= (file.len() + ERROR_OCTETS) as u64,
        "a decode of {} octets asked for {octets}",
        file.len()
    );
    let snapshot = decoded.ok()?;

    assert!(allocated <= 3, "a decode allocated {allocated} times");
    assert!(
        octets <= file.len() as u64,
        "a decode of {} octets asked for {octets}",
        file.len()
    );
    assert!(
        file.len() <= MAX_LEN,
        "a file past the format's size decoded"
    );
    let certificates = [
        &snapshot.operational_certificate,
        &snapshot.issuer_certificates[0],
        &snapshot.issuer_certificates[1],
    ];
    for certificate in certificates {
        assert!(certificate.len() <= MAX_CERTIFICATE_PEM_OCTETS);
    }
    let again = encode(object(), &snapshot).expect("what decoded encodes");
    assert_eq!(again, file, "a file decoded that no save writes");
    assert!(
        decode(another(), &file).is_err(),
        "a file decoded for another object"
    );
    assert_eq!(
        decode(object(), &again).expect("what encoded decodes"),
        snapshot
    );
    Some(snapshot)
}

#[cfg(test)]
mod seeds {
    //! The seed inputs in `seeds/sc_port_restore/`: files built with the
    //! codec, each laid out as the target's input. [`seeds_are_saved`]
    //! holds the files to what this module builds (`SEEDS_WRITE=1 cargo
    //! test` writes them again), and [`every_seed_passes`] replays every
    //! file there, so a minimized failing input saved beside them stays a
    //! regression test.

    use std::fs;
    use std::path::{Path, PathBuf};

    use super::*;
    use bacnet_objects::network_port::ScPortOrigin::{self, Changed, Configured};

    fn directory() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("seeds")
            .join("sc_port_restore")
    }

    const PEM: &[u8] = b"-----BEGIN CERTIFICATE-----\nQUJDREVG\n-----END CERTIFICATE-----\n";

    fn input(setup: u8, file: &[u8]) -> Vec<u8> {
        let mut input = vec![setup];
        input.extend_from_slice(file);
        input
    }

    /// A file of certificates and of settings, each with who gave it.
    fn saved(
        (certificates, issuers): (ScPortOrigin, [&[u8]; 2]),
        (settings, initiate, accept): (ScPortOrigin, bool, bool),
    ) -> Vec<u8> {
        let issuers = issuers.map(<[u8]>::to_vec);
        let operational = PEM.to_vec();
        let snapshot = ScPortSnapshot::new(
            certificates,
            operational,
            issuers,
            settings,
            initiate,
            accept,
        );
        encode(object(), &snapshot).unwrap()
    }

    /// Each seed, whether it decodes, and its octets.
    fn generated() -> Vec<(&'static str, bool, Vec<u8>)> {
        let sound = saved((Changed, [PEM, b""]), (Changed, false, true));
        let changed = |at: usize, to: u8| {
            let mut file = sound.clone();
            file[at] = to;
            file
        };
        let flags = 12;
        vec![
            ("sound", true, input(0, &sound)),
            ("sound-sealed", true, input(SEAL, &sound)),
            (
                "both-issuers",
                true,
                input(0, &saved((Changed, [PEM, PEM]), (Changed, true, true))),
            ),
            (
                "configured",
                true,
                input(
                    0,
                    &saved((Configured, [PEM, b""]), (Configured, true, true)),
                ),
            ),
            (
                "changed-certificates",
                true,
                input(0, &saved((Changed, [PEM, b""]), (Configured, true, true))),
            ),
            (
                "changed-settings",
                true,
                input(0, &saved((Configured, [PEM, b""]), (Changed, true, false))),
            ),
            (
                "second-issuer",
                true,
                input(0, &saved((Changed, [b"", PEM]), (Changed, true, false))),
            ),
            (
                "no-issuer",
                true,
                input(0, &saved((Changed, [b"", b""]), (Changed, false, false))),
            ),
            ("flipped", false, input(0, &changed(flags + 9, b'X'))),
            // Behind a sound checksum: flags no save writes, a length past
            // the file, a length past the cap, octets after the last
            // certificate, a later version and another object.
            ("sealed-flags", false, input(SEAL, &changed(flags, 0x10))),
            ("sealed-long", false, input(SEAL, &changed(flags + 4, 0xFF))),
            ("sealed-huge", false, input(SEAL, &changed(flags + 1, 0x7F))),
            ("sealed-tail", false, {
                let mut file = sound.clone();
                file.extend_from_slice(&[0; 6]);
                input(SEAL, &file)
            }),
            ("sealed-version-2", false, input(SEAL, &changed(7, b'2'))),
            ("sealed-other-object", false, {
                input(
                    SEAL,
                    &encode(
                        another(),
                        &ScPortSnapshot::new(
                            Changed,
                            PEM.to_vec(),
                            [PEM.to_vec(), Vec::new()],
                            Changed,
                            false,
                            true,
                        ),
                    )
                    .unwrap(),
                )
            }),
            ("cut", false, input(0, &sound[..sound.len() - 9])),
            ("empty", false, vec![0]),
        ]
    }

    #[test]
    fn seeds_are_saved() {
        let directory = directory();
        if std::env::var_os("SEEDS_WRITE").is_some() {
            fs::create_dir_all(&directory).unwrap();
            for (name, _, octets) in generated() {
                fs::write(directory.join(name), octets).unwrap();
            }
        }
        for (name, _, octets) in generated() {
            let saved = fs::read(directory.join(name))
                .unwrap_or_else(|error| panic!("{name}: {error}; SEEDS_WRITE=1 writes it"));
            assert_eq!(saved, octets, "{name}; SEEDS_WRITE=1 writes it again");
        }
    }

    #[test]
    fn every_seed_passes() {
        let mut replayed = 0;
        for entry in fs::read_dir(directory()).unwrap() {
            check(&fs::read(entry.unwrap().path()).unwrap());
            replayed += 1;
        }
        assert!(replayed >= generated().len());
    }

    /// The seeds reach what their names say: the sound ones decode, and
    /// each damaged one is refused.
    #[test]
    fn the_seeds_decode_or_not_as_named() {
        for (name, decodes, octets) in generated() {
            assert_eq!(check(&octets).is_some(), decodes, "{name}");
        }
    }
}
