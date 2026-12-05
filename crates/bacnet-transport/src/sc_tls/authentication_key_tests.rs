//! ML-DSA private keys that are not what they should be (#2872). The TLS
//! library reads the key and checks it against the leaf; these tests pin
//! that a damaged key never becomes a configuration, under either policy,
//! and which typed error names it. An ML-DSA private key has three
//! encodings (the 32-byte seed, the expanded key, or both); the test PKI
//! writes the seed, and the other two are built here from the same key.

use aws_lc_rs::encoding::AsRawBytes;
use aws_lc_rs::signature::{ML_DSA_65_SIGNING, ML_DSA_87_SIGNING, PqdsaKeyPair};
use bacnet_test_pki::{KeyAlg, Leaf};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer, alg_id};

use super::super::authentication_test_support::{Site, required_node};
use super::super::{ScNodeTlsConfig, ScTlsConfigError};

/// One DER element: `tag`, a definite length, `content`.
fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match content.len() {
        len @ 0..=0x7f => out.push(len as u8),
        len @ 0x80..=0xff => out.extend([0x81, len as u8]),
        len => out.extend([0x82, (len >> 8) as u8, len as u8]),
    }
    out.extend(content);
    out
}

/// A private key's three encodings.
enum Form<'a> {
    Seed(&'a [u8]),
    Expanded(&'a [u8]),
    Both(&'a [u8], &'a [u8]),
}

/// A PKCS#8 structure for `keys` around `form`, with NULL parameters
/// beside the algorithm's identifier if asked: the algorithm has none.
fn pkcs8(keys: KeyAlg, form: &Form<'_>, parameters: bool) -> Vec<u8> {
    let mut algorithm = match keys {
        KeyAlg::MlDsa65 => alg_id::ML_DSA_65,
        KeyAlg::MlDsa87 => alg_id::ML_DSA_87,
        other => panic!("{other:?}"),
    }
    .as_ref()
    .to_vec();
    if parameters {
        algorithm.extend([0x05, 0x00]);
    }
    let private = match form {
        Form::Seed(seed) => der(0x80, seed),
        Form::Expanded(expanded) => der(0x04, expanded),
        Form::Both(seed, expanded) => der(0x30, &[der(0x04, seed), der(0x04, expanded)].concat()),
    };
    let body = [
        vec![0x02, 0x01, 0x00],
        der(0x30, &algorithm),
        der(0x04, &private),
    ]
    .concat();
    der(0x30, &body)
}

/// The seed and the expanded key of `leaf`'s private key.
fn halves(keys: KeyAlg, leaf: &Leaf) -> (Vec<u8>, Vec<u8>) {
    let written = leaf.key().pkcs8();
    let seed = written[written.len() - 32..].to_vec();
    // The builder above writes what the test PKI wrote, byte for byte.
    assert_eq!(pkcs8(keys, &Form::Seed(&seed), false), written);
    let algorithm = match keys {
        KeyAlg::MlDsa65 => &ML_DSA_65_SIGNING,
        _ => &ML_DSA_87_SIGNING,
    };
    let pair = PqdsaKeyPair::from_pkcs8(algorithm, written).unwrap();
    let expanded = pair.private_key().as_raw_bytes().unwrap().as_ref().to_vec();
    (seed, expanded)
}

fn build(site: &Site, leaf: &Leaf, key: Vec<u8>) -> Result<ScNodeTlsConfig, ScTlsConfigError> {
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key));
    ScNodeTlsConfig::from_der(vec![site.ca.der()], leaf.chain(), key)
}

fn flipped(bytes: &[u8], bit: usize) -> Vec<u8> {
    let mut out = bytes.to_vec();
    out[bit / 8] ^= 1 << (bit % 8);
    out
}

/// A key the library could not read, or one that is not the leaf's.
fn refused(result: Result<ScNodeTlsConfig, ScTlsConfigError>, what: &str) -> ScTlsConfigError {
    let error = result
        .map(drop)
        .expect_err(&format!("{what}: a configuration was built"));
    assert!(
        matches!(
            error,
            ScTlsConfigError::UnusableKey { .. } | ScTlsConfigError::KeyMismatch
        ),
        "{what}: {error:?}"
    );
    error
}

#[test]
fn every_encoding_of_the_right_key_loads_and_takes_the_policy() {
    for keys in [KeyAlg::MlDsa65, KeyAlg::MlDsa87] {
        let site = Site::new(keys);
        let leaf = site.leaf();
        let (seed, expanded) = halves(keys, &leaf);
        for (name, form) in [
            ("seed", Form::Seed(&seed)),
            ("expanded", Form::Expanded(&expanded)),
            ("both", Form::Both(&seed, &expanded)),
        ] {
            let config = build(&site, &leaf, pkcs8(keys, &form, false))
                .unwrap_or_else(|error| panic!("{keys:?} {name}: {error}"));
            required_node(config);
        }
    }
}

#[test]
fn a_key_with_a_flipped_bit_is_not_the_leafs() {
    for keys in [KeyAlg::MlDsa65, KeyAlg::MlDsa87] {
        let site = Site::new(keys);
        let leaf = site.leaf();
        let (seed, expanded) = halves(keys, &leaf);
        // Every bit of the seed makes another key pair.
        for bit in 0..seed.len() * 8 {
            let key = pkcs8(keys, &Form::Seed(&flipped(&seed, bit)), false);
            let error = refused(build(&site, &leaf, key), "seed");
            assert!(
                matches!(error, ScTlsConfigError::KeyMismatch),
                "{keys:?} bit {bit}: {error:?}"
            );
        }
        // With both halves present a bit flipped in either one makes them
        // disagree, wherever in the expanded key it is.
        for bit in (0..seed.len() * 8).step_by(37) {
            let key = pkcs8(keys, &Form::Both(&flipped(&seed, bit), &expanded), false);
            refused(build(&site, &leaf, key), "both, seed flipped");
        }
        for bit in (0..expanded.len() * 8).step_by(1009) {
            let key = pkcs8(keys, &Form::Both(&seed, &flipped(&expanded, bit)), false);
            refused(build(&site, &leaf, key), "both, expanded key flipped");
        }
    }
}

/// The seed of one key beside the expanded key of another: each half is a
/// good key, and the pair is refused.
#[test]
fn a_seed_and_an_expanded_key_that_disagree_are_refused() {
    for keys in [KeyAlg::MlDsa65, KeyAlg::MlDsa87] {
        let site = Site::new(keys);
        let (leaf, other) = (site.leaf(), site.leaf());
        let (seed, expanded) = halves(keys, &leaf);
        let (other_seed, other_expanded) = halves(keys, &other);
        for (name, form) in [
            (
                "its seed, another's expanded key",
                Form::Both(&seed, &other_expanded),
            ),
            (
                "another's seed, its expanded key",
                Form::Both(&other_seed, &expanded),
            ),
        ] {
            let error = refused(build(&site, &leaf, pkcs8(keys, &form, false)), name);
            assert!(
                matches!(error, ScTlsConfigError::UnusableKey { .. }),
                "{keys:?} {name}: {error:?}"
            );
        }
        // A whole other key, in any form, is a mismatch.
        for form in [
            Form::Seed(&other_seed),
            Form::Expanded(&other_expanded),
            Form::Both(&other_seed, &other_expanded),
        ] {
            let error = refused(
                build(&site, &leaf, pkcs8(keys, &form, false)),
                "another key",
            );
            assert!(matches!(error, ScTlsConfigError::KeyMismatch), "{error:?}");
        }
    }
}

#[test]
fn a_key_with_parameters_or_cut_short_or_of_the_other_level_is_refused() {
    for keys in [KeyAlg::MlDsa65, KeyAlg::MlDsa87] {
        let site = Site::new(keys);
        let leaf = site.leaf();
        let (seed, expanded) = halves(keys, &leaf);
        for (name, form) in [
            ("seed", Form::Seed(&seed)),
            ("expanded", Form::Expanded(&expanded)),
            ("both", Form::Both(&seed, &expanded)),
        ] {
            let key = pkcs8(keys, &form, true);
            let error = refused(build(&site, &leaf, key), "parameters present");
            assert!(
                matches!(error, ScTlsConfigError::UnusableKey { .. }),
                "{keys:?} {name}: {error:?}"
            );
        }
        // Cut short at every length. (A byte after the whole structure is
        // the library's to judge, and it reads the same key from it.)
        let whole = pkcs8(keys, &Form::Seed(&seed), false);
        for len in 0..whole.len() {
            refused(build(&site, &leaf, whole[..len].to_vec()), "cut short");
        }
        // A seed or an expanded key shorter or longer than the algorithm's.
        for form in [
            Form::Seed(&seed[..31]),
            Form::Seed(&[seed.as_slice(), &[0]].concat()),
            Form::Expanded(&expanded[..expanded.len() - 1]),
            Form::Both(&seed[..31], &expanded),
        ] {
            refused(build(&site, &leaf, pkcs8(keys, &form, false)), "wrong size");
        }
        // The same seed under the other level's identifier is another key.
        let other = match keys {
            KeyAlg::MlDsa65 => KeyAlg::MlDsa87,
            _ => KeyAlg::MlDsa65,
        };
        refused(
            build(&site, &leaf, pkcs8(other, &Form::Seed(&seed), false)),
            "the other level",
        );
    }
}
