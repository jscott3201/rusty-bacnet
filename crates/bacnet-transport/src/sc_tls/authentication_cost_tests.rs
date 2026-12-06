//! What ML-DSA costs on the accept path (#2872), as a printing test: it is
//! a measurement to read, not a check, so it is ignored by default. Run it
//! optimized, or the numbers are those of an unoptimized TLS library:
//!
//! ```text
//! cargo nextest run -p bacnet-transport --features sc-tls --release \
//!     --run-ignored only --no-capture -E 'test(ml_dsa_cost)'
//! ```
//!
//! It prints, for a P-256, an ML-DSA-65 and an ML-DSA-87 site: the time of
//! one handshake signature by the site's leaf key, the time of one full
//! mutual handshake with both ends' work on one thread (an upper bound on
//! the accepting end's share), and what a burst of the hub's default
//! `max_handshakes` such handshakes takes on one core against the hub's
//! default TLS deadline.

use std::time::{Duration, Instant};

use bacnet_test_pki::KeyAlg;
use rustls::SignatureScheme;

use super::super::authentication_test_support::{Site, handshake, node};
use super::super::key_exchange;
use crate::sc_hub::{DEFAULT_MAX_HANDSHAKES, ScHubHandshakeTimeouts};

const SIGNATURES: u32 = 200;
const HANDSHAKES: usize = 40;

fn micros(total: Duration, count: u32) -> f64 {
    total.as_secs_f64() * 1e6 / f64::from(count)
}

#[test]
#[ignore = "a measurement: run with --release --run-ignored only --no-capture"]
fn ml_dsa_cost_on_the_accept_path() {
    let deadline = ScHubHandshakeTimeouts::default().tls();
    println!(
        "site key   | sign (us) | full handshake, both ends (us) | {DEFAULT_MAX_HANDSHAKES} on one core (ms) | TLS deadline (ms)"
    );
    for (keys, scheme, required) in [
        (KeyAlg::P256, SignatureScheme::ECDSA_NISTP256_SHA256, false),
        (KeyAlg::MlDsa65, SignatureScheme::ML_DSA_65, false),
        (KeyAlg::MlDsa65, SignatureScheme::ML_DSA_65, true),
        (KeyAlg::MlDsa87, SignatureScheme::ML_DSA_87, false),
        (KeyAlg::MlDsa87, SignatureScheme::ML_DSA_87, true),
    ] {
        let site = Site::new(keys);
        let leaf = site.leaf();
        let key = key_exchange::base()
            .key_provider
            .load_private_key(leaf.key().der())
            .unwrap();
        let signer = key.choose_scheme(&[scheme]).unwrap();
        // The size of what a CertificateVerify signs: a fixed prefix and a
        // transcript hash.
        let message = [0x5a_u8; 130];
        let start = Instant::now();
        for _ in 0..SIGNATURES {
            std::hint::black_box(signer.sign(&message).unwrap());
        }
        let sign = micros(start.elapsed(), SIGNATURES);

        // Full handshakes only: each client has its own session store.
        let trust = [site.ca.der()];
        let build = |required: bool| {
            let config = node(&trust, &leaf);
            if required {
                super::super::authentication_test_support::required_node(config)
            } else {
                config
            }
        };
        let server = build(required);
        let clients: Vec<_> = (0..HANDSHAKES).map(|_| build(required)).collect();
        let start = Instant::now();
        for client in &clients {
            let ended = handshake(&client.clients().direct, server.server().main());
            assert!(ended.connected());
        }
        let full = micros(start.elapsed(), u32::try_from(HANDSHAKES).unwrap());
        let burst_ms = full * DEFAULT_MAX_HANDSHAKES as f64 / 1000.0;
        println!(
            "{:<10} | {sign:>9.0} | {full:>30.0} | {burst_ms:>20.1} | {}{}",
            format!("{keys:?}"),
            deadline.as_millis(),
            if required { "  (ml-dsa-required)" } else { "" },
        );
        assert!(Duration::from_secs_f64(burst_ms / 1000.0) < deadline);
    }
}
