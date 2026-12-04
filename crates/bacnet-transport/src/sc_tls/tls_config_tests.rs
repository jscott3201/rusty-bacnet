use super::*;
use crate::sc_tls::ScTlsInput;
use rcgen::{CertificateParams, Issuer, KeyPair};
use rustls::pki_types::{PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer};

struct Material {
    ca: CertificateDer<'static>,
    leaf: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

impl Material {
    fn new(years: Option<(i32, i32)>) -> Self {
        let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_key = KeyPair::generate().unwrap();
        let cert = ca.self_signed(&ca_key).unwrap();
        let mut params = CertificateParams::new(vec!["node".into()]).unwrap();
        if let Some((start, end)) = years {
            params.not_before = rcgen::date_time_ymd(start, 1, 1);
            params.not_after = rcgen::date_time_ymd(end, 1, 1);
        }
        let key = KeyPair::generate().unwrap();
        let leaf = params
            .signed_by(&key, &Issuer::from_params(&ca, &ca_key))
            .unwrap();
        Self {
            ca: cert.der().clone(),
            leaf: leaf.der().clone(),
            key: PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        }
    }

    fn policy(&self) -> ScNodeTlsConfig {
        ScNodeTlsConfig::from_der(
            vec![self.ca.clone()],
            vec![self.leaf.clone()],
            self.key.clone_key(),
        )
        .unwrap()
    }
}

/// The configuration error `result` holds, which shows no key material.
fn refused(result: Result<ScNodeTlsConfig, ScTlsConfigError>) -> ScTlsConfigError {
    let error = result.unwrap_err();
    assert!(!error.to_string().contains("PRIVATE KEY"));
    error
}

#[test]
fn node_tls_factory_requires_nonempty_ca_and_identity() {
    let m = Material::new(None);
    let error = refused(ScNodeTlsConfig::from_der(
        vec![],
        vec![m.leaf.clone()],
        m.key.clone_key(),
    ));
    assert!(
        matches!(
            error,
            ScTlsConfigError::NoCertificate {
                input: ScTlsInput::CaBundle,
                ..
            }
        ),
        "{error:?}"
    );
    let error = refused(ScNodeTlsConfig::from_der(vec![m.ca], vec![], m.key));
    assert!(
        matches!(
            error,
            ScTlsConfigError::NoCertificate {
                input: ScTlsInput::CertificateChain,
                ..
            }
        ),
        "{error:?}"
    );
}

#[test]
fn node_tls_factory_rejects_malformed_der_in_every_position() {
    let m = Material::new(None);
    for position in 0..3 {
        let mut ca = vec![m.ca.clone(); 3];
        ca[position] = CertificateDer::from(vec![1, 2, 3]);
        let error = refused(ScNodeTlsConfig::from_der(
            ca,
            vec![m.leaf.clone()],
            m.key.clone_key(),
        ));
        assert!(
            matches!(error, ScTlsConfigError::UnusableCertificate { input: ScTlsInput::CaBundle, index, .. } if index == position),
            "{error:?}"
        );
        let mut chain = vec![m.leaf.clone(), m.ca.clone(), m.ca.clone()];
        chain[position] = CertificateDer::from(vec![1, 2, 3]);
        let error = refused(ScNodeTlsConfig::from_der(
            vec![m.ca.clone()],
            chain,
            m.key.clone_key(),
        ));
        assert!(
            matches!(error, ScTlsConfigError::UnusableCertificate { input: ScTlsInput::CertificateChain, index, .. } if index == position),
            "{error:?}"
        );
    }
}

#[test]
fn node_tls_factory_rejects_unusable_and_mismatched_keys() {
    let m = Material::new(None);
    for key in [
        PrivatePkcs8KeyDer::from(vec![1, 2, 3]).into(),
        PrivatePkcs1KeyDer::from(vec![1, 2, 3]).into(),
        PrivateSec1KeyDer::from(vec![1, 2, 3]).into(),
    ] {
        let error = refused(ScNodeTlsConfig::from_der(
            vec![m.ca.clone()],
            vec![m.leaf.clone()],
            key,
        ));
        assert!(
            matches!(error, ScTlsConfigError::UnusableKey { .. }),
            "{error:?}"
        );
    }
    let error = refused(ScNodeTlsConfig::from_der(
        vec![m.ca],
        vec![m.leaf],
        Material::new(None).key,
    ));
    assert!(matches!(error, ScTlsConfigError::KeyMismatch), "{error:?}");
}

#[test]
fn node_tls_factory_owns_material_and_clones_share_the_entire_policy() {
    fn traits<T: Clone + Send + Sync>() {}
    traits::<ScNodeTlsConfig>();
    let m = Material::new(None);
    let config = m.policy();
    drop(m);
    let clone = config.clone();
    assert!(Arc::ptr_eq(&config.clients.direct, &clone.clients.direct));
    drop(config);
    assert_eq!(format!("{clone:?}"), "ScNodeTlsConfig { .. }");
    assert!(!clone.clients.direct.enable_early_data);
}

#[test]
fn node_tls_factory_does_not_preflight_local_dates_or_issuer_authorization() {
    for dates in [None, Some((2000, 2001)), Some((4090, 4091))] {
        let m = Material::new(dates);
        let _same_issuer = m.policy();
        // Trust and local identity need not have the same issuer to construct.
        ScNodeTlsConfig::from_der(vec![Material::new(None).ca], vec![m.leaf], m.key).unwrap();
    }
}

/// Printing a decoded key must show none of its bytes, in any of the forms
/// `Debug` gives a byte slice: decimal, and lower- or upper-case hex with or
/// without separators. What the clearing wrapper prints instead is its
/// business (zeroize changed that text in 1.9.2).
#[test]
fn a_decoded_key_prints_no_key_bytes() {
    let pair = KeyPair::generate().unwrap();
    let der = pair.serialize_der();
    let key = crate::sc_tls::material::single_key(pair.serialize_pem().as_bytes()).unwrap();
    let shown = format!("{key:?}").to_lowercase();
    let inner = |text: String| text.trim_matches(['[', ']']).to_lowercase();
    // Every 8-byte run of the key's DER, so no part of it is left out.
    for run in der.windows(8) {
        let forms = [
            inner(format!("{run:?}")),
            inner(format!("{run:x?}")),
            inner(format!("{run:02x?}")),
            run.iter().map(|byte| format!("{byte:02x}")).collect(),
            run.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<Vec<_>>()
                .join(" "),
            run.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<Vec<_>>()
                .join(":"),
        ];
        for form in forms {
            assert!(!shown.contains(&form), "key bytes {form} in {shown}");
        }
    }
    // The check can see bytes: a plain slice does print them.
    assert!(format!("{:?}", &der[..]).contains(&inner(format!("{:?}", &der[..8]))));
}

/// A reader that hands out at most `chunk` bytes per call, as a pipe does.
struct Trickle<'a> {
    data: &'a [u8],
    chunk: usize,
}

impl std::io::Read for Trickle<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = self.chunk.min(self.data.len()).min(out.len());
        out[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

#[test]
fn a_bounded_read_with_no_length_hint_loads_and_still_refuses_an_oversized_input() {
    use crate::sc_tls::material::read_limited;
    let data: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
    let trickle = |chunk| Trickle { data: &data, chunk };
    for (hint, chunk) in [(0, 7), (0, 4096), (10, 1), (5000, 5000)] {
        let got = read_limited(trickle(chunk), hint, 8192).unwrap();
        assert_eq!(&got[..], &data[..], "hint {hint}, chunk {chunk}");
    }
    // At the limit it is kept whole; past it, the result is one byte over.
    assert_eq!(read_limited(trickle(100), 0, 5000).unwrap().len(), 5000);
    assert_eq!(read_limited(trickle(100), 0, 4999).unwrap().len(), 5000);
    assert_eq!(read_limited(trickle(100), 0, 100).unwrap().len(), 101);
    let empty = Trickle {
        data: &[],
        chunk: 1,
    };
    assert!(read_limited(empty, 0, 100).unwrap().is_empty());
}

/// The versions in a ClientHello record's `supported_versions` extension
/// (type 43), which the library's reader does not expose: a walk over the
/// cleartext record's length fields.
fn supported_versions(record: &[u8]) -> Vec<u16> {
    let u16_at = |at: usize| usize::from(u16::from_be_bytes([record[at], record[at + 1]]));
    // Record and handshake headers, legacy_version, random.
    let mut at = 5 + 4 + 2 + 32;
    at += 1 + usize::from(record[at]); // session id
    at += 2 + u16_at(at); // cipher suites
    at += 1 + usize::from(record[at]); // compression
    let end = at + 2 + u16_at(at);
    at += 2;
    while at < end {
        let (kind, len) = (u16_at(at), u16_at(at + 2));
        if kind == 43 {
            let list = &record[at + 5..at + 4 + len];
            return list
                .chunks(2)
                .map(|v| u16::from_be_bytes([v[0], v[1]]))
                .collect();
        }
        at += 4 + len;
    }
    Vec::new()
}

fn first_flight(config: &ScNodeTlsConfig) -> (usize, Vec<u16>, Vec<rustls::CipherSuite>) {
    let name = rustls::pki_types::ServerName::try_from("hub.example").unwrap();
    let mut client =
        rustls::ClientConnection::new(Arc::clone(&config.clients.direct), name).unwrap();
    let mut wire = Vec::new();
    client.write_tls(&mut wire).unwrap();
    // TLS 1.3 (0x0304) is the only version offered, though this test build
    // compiles TLS 1.2 in.
    assert_eq!(supported_versions(&wire), [0x0304]);
    // Read back with the library's own ClientHello reader.
    let mut acceptor = rustls::server::Acceptor::default();
    acceptor.read_tls(&mut &wire[..]).unwrap();
    let accepted = acceptor
        .accept()
        .ok()
        .flatten()
        .expect("a whole ClientHello");
    let hello = accepted.client_hello();
    let groups = hello.named_groups().expect("supported_groups");
    (
        wire.len(),
        groups.iter().map(|group| u16::from(*group)).collect(),
        hello.cipher_suites().to_vec(),
    )
}

/// What a node actually puts on the wire first, per policy: its groups in
/// policy order, the three TLS 1.3 suites and no TLS 1.2 one (this test
/// build compiles TLS 1.2 in), and a first flight whose size shows whether
/// a hybrid key share is in it.
#[test]
fn the_first_flight_carries_the_policys_groups_and_only_tls13_suites() {
    use crate::sc::ScKeyExchangeGroup as Group;
    use rustls::CipherSuite as S;
    let m = Material::new(None);
    let default = m.policy();
    assert_eq!(
        default.key_exchange_policy(),
        ScKeyExchangePolicy::PreferHybrid
    );
    assert!(!default.key_exchange_fips_fallback());
    for policy in ScKeyExchangePolicy::ALL.iter().copied() {
        let config = m.policy().with_key_exchange_policy(policy).unwrap();
        assert_eq!(config.key_exchange_policy(), policy);
        let (len, groups, suites) = first_flight(&config);
        assert_eq!(
            groups,
            policy.groups().map(Group::code_point).collect::<Vec<_>>(),
            "{policy}"
        );
        assert_eq!(
            suites,
            [
                S::TLS13_AES_256_GCM_SHA384,
                S::TLS13_AES_128_GCM_SHA256,
                S::TLS13_CHACHA20_POLY1305_SHA256
            ],
            "{policy}"
        );
        match policy {
            // The 1216-byte X25519MLKEM768 share is in the first flight.
            ScKeyExchangePolicy::PreferHybrid | ScKeyExchangePolicy::HybridRequired => {
                assert!((1400..1700).contains(&len), "{policy}: {len} bytes")
            }
            ScKeyExchangePolicy::ClassicalOnly => {
                assert!(len < 400, "{policy}: {len} bytes");
                assert!(
                    groups
                        .iter()
                        .all(|group| !Group::from_code_point(*group).post_quantum())
                );
            }
        }
    }
    // The default configuration offers what prefer-hybrid does.
    assert_eq!(first_flight(&default).1, [4588, 4587, 29, 23, 24]);
}

#[test]
fn setting_the_policy_rebuilds_both_roles_and_keeps_the_identity() {
    let m = Material::new(None);
    let default = m.policy();
    let required = default
        .clone()
        .with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
        .unwrap();
    let names = |groups: &[&'static dyn rustls::crypto::SupportedKxGroup]| -> Vec<u16> {
        groups.iter().map(|group| u16::from(group.name())).collect()
    };
    assert_eq!(
        names(&required.clients.direct.crypto_provider().kx_groups),
        [4588, 4587]
    );
    assert_eq!(
        names(&required.server.main().crypto_provider().kx_groups),
        [4588, 4587]
    );
    // The direct listener chooses as a hub does (#2887): only prefer-hybrid
    // has a second, hybrid-only list, on the main one's session store.
    assert!(required.server.hybrid_only().is_none());
    let hybrid_only = default.server.hybrid_only().expect("prefer-hybrid selects");
    assert_eq!(
        names(&hybrid_only.crypto_provider().kx_groups),
        [4588, 4587]
    );
    assert!(Arc::ptr_eq(
        &hybrid_only.session_storage,
        &default.server.main().session_storage
    ));
    // New configurations, so a new session cache; the original is untouched.
    assert!(!Arc::ptr_eq(
        &default.clients.direct,
        &required.clients.direct
    ));
    assert_eq!(
        names(&default.clients.direct.crypto_provider().kx_groups),
        [4588, 4587, 29, 23, 24]
    );
    assert_eq!(
        names(&default.server.main().crypto_provider().kx_groups),
        [4588, 4587, 29, 23, 24]
    );
    // One parsed key serves every configuration; no second copy is made.
    assert!(Arc::ptr_eq(
        &default.material.certified,
        &required.material.certified
    ));
    // Clones carry the policy.
    assert_eq!(
        required.clone().key_exchange_policy(),
        ScKeyExchangePolicy::HybridRequired
    );
    for config in [&default, &required] {
        assert!(config.clients.direct.client_auth_cert_resolver.has_certs());
        assert_eq!(
            config.clients.direct.crypto_provider().cipher_suites.len(),
            3,
            "TLS 1.3 suites only"
        );
    }
}

/// The peer chain limit and the key-exchange policy are set apart and kept
/// apart (#2891): each rebuild keeps the other, and the identity.
#[test]
fn the_peer_chain_limit_and_the_policy_each_survive_the_other_being_set() {
    let m = Material::new(None);
    let default = m.policy();
    assert_eq!(default.peer_chain_limit(), ScPeerChainLimit::DEFAULT);
    let three = ScPeerChainLimit::new(3).unwrap();
    let both = default
        .clone()
        .with_key_exchange_policy(ScKeyExchangePolicy::HybridRequired)
        .unwrap()
        .with_peer_chain_limit(three)
        .unwrap();
    assert_eq!(both.peer_chain_limit(), three);
    assert_eq!(
        both.key_exchange_policy(),
        ScKeyExchangePolicy::HybridRequired
    );
    let back = both
        .with_key_exchange_policy(ScKeyExchangePolicy::ClassicalOnly)
        .unwrap();
    assert_eq!(back.peer_chain_limit(), three);
    // A new configuration, from the one parsed key.
    assert!(!Arc::ptr_eq(&default.clients.direct, &back.clients.direct));
    assert!(Arc::ptr_eq(
        &default.material.certified,
        &back.material.certified
    ));
}

/// A setter asked for what is already set rebuilds nothing, and the chain
/// limit's setter keeps the policy as resolved instead of running the FIPS
/// guard again, so a fallback, and its warning, happens once per
/// configuration (#2891).
#[test]
fn setters_rebuild_only_on_a_change_and_never_resolve_the_policy_again() {
    let m = Material::new(None);
    let default = m.policy();
    let same = default
        .clone()
        .with_key_exchange_policy(ScKeyExchangePolicy::PreferHybrid)
        .unwrap()
        .with_peer_chain_limit(ScPeerChainLimit::DEFAULT)
        .unwrap();
    assert!(Arc::ptr_eq(&same.clients.direct, &default.clients.direct));
    // As the FIPS guard leaves a configuration that fell back. On this CPU
    // the guard resolves prefer-hybrid to itself, so a second run shows.
    let fallen = KeyExchange {
        policy: ScKeyExchangePolicy::ClassicalOnly,
        fips_fallback: true,
    };
    let mut fell_back = default;
    fell_back.settings.key_exchange = fallen;
    let limited = fell_back
        .with_peer_chain_limit(ScPeerChainLimit::new(3).unwrap())
        .unwrap();
    assert_eq!(limited.settings.key_exchange, fallen);
    let names: Vec<u16> = (limited.clients.direct.crypto_provider().kx_groups.iter())
        .map(|group| u16::from(group.name()))
        .collect();
    assert_eq!(names, [29, 23, 24]);
    assert!(limited.server.hybrid_only().is_none());
    // Prefer-hybrid is what it asked for: nothing to rebuild.
    let again = limited
        .clone()
        .with_key_exchange_policy(ScKeyExchangePolicy::PreferHybrid)
        .unwrap();
    assert!(Arc::ptr_eq(&again.clients.direct, &limited.clients.direct));
    assert!(again.key_exchange_fips_fallback());
}

/// What a configuration asked for, which the policy setter compares a new
/// policy with: a fallback the FIPS guard made reads as the prefer-hybrid
/// it was asked as.
#[test]
fn a_rebuild_asks_for_the_policy_that_was_asked_for() {
    let fell_back = KeyExchange {
        policy: ScKeyExchangePolicy::ClassicalOnly,
        fips_fallback: true,
    };
    assert_eq!(fell_back.requested(), ScKeyExchangePolicy::PreferHybrid);
    for policy in ScKeyExchangePolicy::ALL.iter().copied() {
        let chosen = KeyExchange {
            policy,
            fips_fallback: false,
        };
        assert_eq!(chosen.requested(), policy);
    }
}
