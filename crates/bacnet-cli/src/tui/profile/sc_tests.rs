//! BACnet/SC profiles: schema, identity persistence, overrides, and what a
//! saved file may contain. Each test uses its own temporary config root.

use super::service::{Reply, Request, Service};
use super::store::{self, Store};
use super::*;
use crate::tui::app::connection::{Connection, Key, Screen};
use crate::tui::message::Command;
use std::path::{Path, PathBuf};

fn cli(args: &[&str]) -> crate::args::Cli {
    super::tests::cli(args)
}

/// Real PEM files: a self-signed certificate, used as CA and node cert, and
/// its private key. Returns (ca, cert, key) paths and the key's PEM text.
pub(crate) fn pem_files(dir: &Path) -> (PathBuf, PathBuf, PathBuf, String) {
    let pair = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()])
        .unwrap()
        .self_signed(&pair)
        .unwrap();
    let (ca, crt, key) = (
        dir.join("ca.pem"),
        dir.join("node.pem"),
        dir.join("node.key"),
    );
    std::fs::write(&ca, cert.pem()).unwrap();
    std::fs::write(&crt, cert.pem()).unwrap();
    std::fs::write(&key, pair.serialize_pem()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    (ca, crt, key, pair.serialize_pem())
}

/// An SC profile naming `dir`'s files, with no identity yet.
pub(crate) fn sc_profile(dir: &Path, hub: &str) -> Profile {
    let (ca, cert, key, _) = pem_files(dir);
    let mut p = Profile::sc_default();
    let sc = p.sc_mut();
    sc.hub_url = hub.into();
    sc.ca = ca;
    sc.cert = cert;
    sc.key = key;
    p
}

fn service(root: &Path, overrides: Overrides) -> Service {
    Service::new(Ok(Store::new(root.to_owned())), overrides)
}

fn uuid_of(p: &Profile) -> sc::DeviceUuid {
    p.sc.as_ref().unwrap().device_uuid.expect("assigned")
}

/// A B/IP file written before SC support existed, byte for byte.
const BIP_FILE_BEFORE_SC: &str = r#"version = 1
transport = "bip"
authorized_at_unix = 1794000000

[bip]
interface = "127.0.0.1"
port = 0
broadcast = "127.0.0.255"
timeout_ms = 6000
min_interval_ms = 0
bbmd = "127.0.0.2:47809"
ttl = 120
renewal_secs = 30

[safety]
writes = "session"
dangerous = true

[authorized_safety]
writes = "session"
dangerous = true
"#;

#[test]
fn bip_profiles_written_before_sc_support_load_and_save_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("profiles");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("old.toml"), BIP_FILE_BEFORE_SC).unwrap();
    let store = Store::new(root.path().into());
    let p = store.load("old").unwrap();
    assert_eq!(p.transport, Transport::Bip);
    assert_eq!(p.sc, None);
    assert_eq!(p.bip().bbmd, Some("127.0.0.2:47809".parse().unwrap()));
    assert_eq!(p.authorized_at_unix, Some(1_794_000_000));
    store.save("old", &p, false).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("old.toml")).unwrap(),
        BIP_FILE_BEFORE_SC
    );
}

#[test]
fn transport_tables_must_match_and_unknown_sc_keys_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().into());
    let path = root.path().join("profiles/site.toml");
    let dir = tempfile::tempdir().unwrap();
    let mut p = sc_profile(dir.path(), "wss://hub.example:443");
    p.sc_mut().assign_identity().unwrap();
    store.save("site", &p, true).unwrap();
    let good = std::fs::read_to_string(&path).unwrap();
    assert!(good.contains("transport = \"sc\"") && good.contains("[sc]"));
    assert!(!good.contains("[bip]"));
    for text in [
        good.replace("transport = \"sc\"", "transport = \"bip\""),
        good.replace("[sc]", "[bip]"),
        good.replace("[sc]\n", "[sc]\nkey_pem = \"x\"\n"),
        good.replace("[sc]\n", "[sc]\npassword = \"x\"\n"),
        good.replace("wss://hub.example:443", "ws://hub.example:443"),
    ] {
        std::fs::write(&path, &text).unwrap();
        assert!(store.load("site").is_err(), "{text}");
    }
}

#[test]
fn serialized_sc_profile_holds_paths_and_never_pem_or_key_bytes() {
    let root = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let (ca, cert, key, key_pem) = pem_files(files.path());
    let mut p = Profile::sc_default();
    let sc = p.sc_mut();
    sc.hub_url = "wss://hub.example:443/sc".into();
    sc.failover_hub_url = Some("wss://hub2.example:443/sc".into());
    (sc.ca, sc.cert, sc.key) = (ca.clone(), cert.clone(), key.clone());
    service(root.path(), Overrides::default())
        .save("site", p, true, None)
        .unwrap();
    let text = std::fs::read_to_string(root.path().join("profiles/site.toml")).unwrap();
    let table: toml::Table = text.parse().unwrap();
    let saved = table["sc"].as_table().unwrap();
    for (field, path) in [("ca", &ca), ("cert", &cert), ("key", &key)] {
        assert_eq!(saved[field].as_str(), path.to_str(), "{field} in\n{text}");
    }
    assert!(!text.contains("-----"), "PEM armour in\n{text}");
    assert!(!text.contains("PRIVATE"));
    // No run of the key's base64 body, however short, made it in.
    let body: String = key_pem
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .collect();
    for window in body.as_bytes().chunks(12).filter(|c| c.len() == 12) {
        let window = std::str::from_utf8(window).unwrap();
        assert!(!text.contains(window), "key bytes {window} in\n{text}");
    }
    let mut keys: Vec<_> = saved.keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "ca",
            "cert",
            "connect_timeout_ms",
            "device_uuid",
            "failover_hub_url",
            "hub_url",
            "key",
            "min_interval_ms",
            "reconnect",
            "reconnect_initial_delay_ms",
            "reconnect_max_delay_ms",
            "reconnect_max_retries",
            "timeout_ms",
            "vmac"
        ]
    );
}

#[test]
fn sc_device_uuid_is_generated_once_and_identical_across_three_restarts() {
    let root = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let p = sc_profile(files.path(), "wss://127.0.0.1:47808");
    let Reply::Loaded { profile: saved, .. } = service(root.path(), Overrides::default())
        .save("site", p, true, None)
        .unwrap()
    else {
        panic!("save replies with the profile");
    };
    let uuid = uuid_of(&saved);
    let vmac = saved.sc.as_ref().unwrap().vmac.unwrap();
    for restart in 0..3 {
        // A fresh service and store over the same directory: a new process.
        let service = service(root.path(), Overrides::default());
        let Reply::Loaded { profile, .. } = service.load("site").unwrap() else {
            panic!("load replies with the profile");
        };
        assert_eq!(uuid_of(&profile), uuid, "restart {restart}");
        let prepared = service.prepare("site", &profile, true, &[]).unwrap();
        assert_eq!(uuid_of(&prepared.resolved), uuid);
        assert_eq!(prepared.resolved.sc.as_ref().unwrap().vmac, Some(vmac));
        let args = prepared.resolved.transport_args().unwrap();
        assert_eq!(args.sc_device_uuid, Some(uuid.0));
    }
    // Saving an edit keeps the identity too.
    let service = service(root.path(), Overrides::default());
    let stored = Store::new(root.path().into()).load("site").unwrap();
    let mut edited = stored.clone();
    edited.sc_mut().timeout_ms = 9000;
    let Reply::Loaded { profile, .. } = service.save("site", edited, false, Some(stored)).unwrap()
    else {
        panic!()
    };
    assert_eq!(uuid_of(&profile), uuid);
}

#[test]
fn a_hand_written_sc_profile_gets_its_identity_on_first_connect_only() {
    let root = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().into());
    let p = sc_profile(files.path(), "wss://127.0.0.1:47808");
    store.save("site", &p, true).unwrap();
    let service = service(root.path(), Overrides::default());
    // Previewing writes nothing.
    service.load("site").unwrap();
    assert_eq!(store.load("site").unwrap(), p);
    // Refused for lack of authorization: no identity is stored either.
    assert!(service.prepare("site", &p, false, &[]).is_err());
    assert_eq!(store.load("site").unwrap().sc.unwrap().device_uuid, None);
    let first = service.prepare("site", &p, true, &[]).unwrap();
    assert_eq!(first.stored, store.load("site").unwrap());
    let uuid = uuid_of(&first.stored);
    let again = service.prepare("site", &first.stored, false, &[]).unwrap();
    assert_eq!(uuid_of(&again.resolved), uuid);
}

#[test]
fn sc_flags_override_profile_fields_and_flags_for_the_other_transport_are_refused() {
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://saved.example:443");
    p.sc_mut().assign_identity().unwrap();
    p.sc_mut().timeout_ms = 9000;
    let flags = cli(&[
        "bacnet",
        "--sc-url",
        "wss://flag.example:8443",
        "--sc-ca",
        "relative-ca.pem",
        "--sc-device-uuid",
        "00112233-4455-6677-8899-aabbccddeeff",
        "--timeout",
        "6000",
        "tui",
        "--profile",
        "site",
    ]);
    let resolved = Overrides::from_cli(&flags).unwrap().resolve(&p).unwrap();
    let (saved, effective) = (p.sc.as_ref().unwrap(), resolved.sc.as_ref().unwrap());
    assert_eq!(effective.hub_url, "wss://flag.example:8443");
    assert!(effective.ca.is_absolute() && effective.ca.ends_with("relative-ca.pem"));
    assert_eq!(effective.cert, saved.cert);
    assert_eq!(
        effective.device_uuid.unwrap().to_string(),
        "00112233-4455-6677-8899-aabbccddeeff"
    );
    assert_eq!(effective.vmac, saved.vmac);
    assert_eq!(effective.timeout_ms, 6000);
    // Absent flags keep every saved value, defaults included.
    let none = Overrides::from_cli(&cli(&["bacnet", "tui", "--profile", "site"])).unwrap();
    assert_eq!(none.resolve(&p).unwrap(), p);
    let bip_flag = cli(&["bacnet", "--port", "47809", "tui", "--profile", "site"]);
    assert!(
        Overrides::from_cli(&bip_flag)
            .unwrap()
            .resolve(&p)
            .unwrap_err()
            .contains("SC profile")
    );
    let sc_flag = cli(&["bacnet", "--sc", "tui", "--profile", "site"]);
    assert!(
        Overrides::from_cli(&sc_flag)
            .unwrap()
            .resolve(&Profile::default())
            .unwrap_err()
            .contains("B/IP profile")
    );
    assert!(Overrides::from_cli(&sc_flag).unwrap().resolve(&p).is_ok());
}

/// One way to break an otherwise valid SC table.
type Break = fn(&mut Sc);

#[test]
fn sc_validation_covers_urls_paths_and_failover() {
    let files = tempfile::tempdir().unwrap();
    let base = sc_profile(files.path(), "wss://hub.example");
    assert_eq!(base.validate(), Ok(()));
    let cases: [(Break, &str); 9] = [
        (|s| s.hub_url = "https://hub".into(), "wss://"),
        (
            |s| {
                s.failover_hub_url = Some("wss://hub2.example".into());
                s.reconnect = false;
            },
            "needs reconnect on",
        ),
        (
            |s| s.connect_timeout_ms = 0,
            "connect_timeout_ms must be 1 to",
        ),
        (
            |s| s.reconnect_initial_delay_ms = 0,
            "reconnect_initial_delay_ms must be greater than zero",
        ),
        (
            |s| s.reconnect_initial_delay_ms = s.reconnect_max_delay_ms + 1,
            "must not exceed",
        ),
        (|s| s.hub_url = "wss://hub:0".into(), "1-65535"),
        (
            |s| s.failover_hub_url = Some("WSS://HUB.example/".into()),
            "differ",
        ),
        (|s| s.failover_hub_url = Some("hub2".into()), "Failover URL"),
        (|s| s.key = PathBuf::new(), "Key file"),
    ];
    for (break_it, why) in cases {
        let mut p = base.clone();
        break_it(p.sc_mut());
        let error = p.validate().unwrap_err();
        assert!(error.contains(why), "{error}");
    }
    // Without an identity there is nothing to connect as.
    assert!(base.transport_args().err().unwrap().contains("UUID"));
}

/// #1831: a primary-only profile reconnects by default, with the client's
/// own backoff and connect timeout; the profile can turn reconnect off and
/// tune both, and what it sets reaches the client's settings.
#[test]
fn sc_reconnect_and_connect_timeout_reach_the_transport_settings() {
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://hub.example");
    p.sc_mut().assign_identity().unwrap();
    // A file written before these keys existed loads with the defaults.
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().into());
    store.save("site", &p, true).unwrap();
    let path = root.path().join("profiles/site.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let old: String = text
        .lines()
        .filter(|l| !l.starts_with("reconnect") && !l.starts_with("connect_timeout_ms"))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_ne!(old, text);
    std::fs::write(&path, old).unwrap();
    assert_eq!(store.load("site").unwrap(), p);

    let args = p.transport_args().unwrap();
    let policy = args
        .sc_reconnect
        .expect("primary-only reconnects by default");
    let default = bacnet_transport::sc::ScReconnectConfig::default();
    assert_eq!(
        (
            policy.initial_delay_ms,
            policy.max_delay_ms,
            policy.max_retries
        ),
        (
            default.initial_delay_ms,
            default.max_delay_ms,
            default.max_retries
        )
    );
    assert_eq!(args.sc_connect_timeout_ms, Some(10_000));
    assert_eq!(args.sc_failover_url, None);

    let sc = p.sc_mut();
    (sc.reconnect_initial_delay_ms, sc.reconnect_max_delay_ms) = (500, 4_000);
    (sc.reconnect_max_retries, sc.connect_timeout_ms) = (sc::Rounds(Some(3)), 2_500);
    let args = p.transport_args().unwrap();
    let policy = args.sc_reconnect.unwrap();
    assert_eq!(
        (
            policy.initial_delay_ms,
            policy.max_delay_ms,
            policy.max_retries
        ),
        (500, 4_000, Some(3))
    );
    assert_eq!(args.sc_connect_timeout_ms, Some(2_500));
    p.sc_mut().reconnect = false;
    assert!(p.transport_args().unwrap().sc_reconnect.is_none(), "off");
}

/// The SC flags override a profile like the others: a failover hub (which
/// turns reconnect back on), `--sc-reconnect`, and the connect timeout.
#[test]
fn sc_failover_reconnect_and_timeout_flags_override_a_profile() {
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://hub.example");
    p.sc_mut().assign_identity().unwrap();
    p.sc_mut().reconnect = false;
    let resolve = |flags: &[&str]| {
        let mut args = vec!["bacnet"];
        args.extend_from_slice(flags);
        args.extend(["tui", "--profile", "site"]);
        Overrides::from_cli(&cli(&args)).unwrap().resolve(&p)
    };
    let effective = resolve(&[
        "--sc-failover-url",
        "wss://hub2.example",
        "--sc-connect-timeout",
        "3000",
    ])
    .unwrap();
    let sc = effective.sc.unwrap();
    assert_eq!(sc.failover_hub_url.as_deref(), Some("wss://hub2.example"));
    assert!(sc.reconnect, "a failover hub brings reconnect");
    assert_eq!(sc.connect_timeout_ms, 3000);
    assert!(resolve(&["--sc-reconnect"]).unwrap().sc.unwrap().reconnect);
    assert!(!resolve(&[]).unwrap().sc.unwrap().reconnect, "kept off");
    let error = resolve(&["--sc-failover-url", "wss://hub.example"]).unwrap_err();
    assert!(error.contains("differ"), "{error}");
}

/// #2871: the key-exchange policy is a profile key by the transport's own
/// names. The default is left out of the file, so a profile written before
/// the key existed is unchanged and its MCP consent still stands; any other
/// policy is written, reaches the transport settings and changes what the
/// consent covered. `--sc-key-exchange` overrides it.
#[test]
fn the_key_exchange_policy_is_a_profile_key_and_a_flag() {
    use bacnet_transport::sc::ScKeyExchangePolicy as Policy;
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://hub.example");
    p.sc_mut().assign_identity().unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().into());
    let path = root.path().join("profiles/site.toml");
    let consented = p.link();

    store.save("site", &p, true).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("key_exchange"), "{text}");
    assert_eq!(
        p.transport_args().unwrap().sc_key_exchange,
        Policy::PreferHybrid
    );

    for policy in [Policy::ClassicalOnly, Policy::HybridRequired] {
        p.sc_mut().key_exchange = sc::KeyExchange(policy);
        store.save("site", &p, false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains(&format!("key_exchange = \"{policy}\"")),
            "{text}"
        );
        assert_eq!(store.load("site").unwrap(), p);
        assert_eq!(p.transport_args().unwrap().sc_key_exchange, policy);
        assert_ne!(p.link(), consented, "a new policy is authorized again");
    }

    // A name that is none of the three is refused, listing them.
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("hybrid-required", "hybrid")).unwrap();
    let error = store.load("site").unwrap_err();
    assert!(
        error.contains("use prefer-hybrid, classical-only, hybrid-required"),
        "{error}"
    );

    // The flag overrides the profile; without it the profile's stands.
    let resolve = |flags: &[&str]| {
        let mut args = vec!["bacnet"];
        args.extend_from_slice(flags);
        args.extend(["tui", "--profile", "site"]);
        let effective = Overrides::from_cli(&cli(&args)).unwrap().resolve(&p);
        effective.unwrap().sc.unwrap().key_exchange.0
    };
    assert_eq!(resolve(&[]), Policy::HybridRequired);
    assert_eq!(
        resolve(&["--sc-key-exchange", "classical-only"]),
        Policy::ClassicalOnly
    );
    assert!(overrides::has_transport_flags(&cli(&[
        "bacnet",
        "--sc",
        "--sc-key-exchange",
        "prefer-hybrid",
        "discover"
    ])));
    // On a named profile that is not an SC one the flag is refused, not
    // dropped. Without a name the command line is refused before this
    // (args/tests.rs).
    let bip = Profile::default();
    let flags = cli(&[
        "bacnet",
        "--sc-key-exchange",
        "hybrid-required",
        "tui",
        "--profile",
        "site",
    ]);
    let error = Overrides::from_cli(&flags)
        .unwrap()
        .resolve(&bip)
        .unwrap_err();
    assert!(error.contains("SC flags"), "{error}");
}

/// #2889: the peer chain limit is a profile key, a whole number from 1 to
/// 16. The default of 4 is left out of the file, so an older profile and
/// its MCP consent are unchanged; another limit is written, reaches the
/// transport settings and changes what the consent covered.
/// `--sc-peer-chain-limit` overrides it, and a profile that is not an SC one
/// refuses the flag.
#[test]
fn the_peer_chain_limit_is_a_profile_key_and_a_flag() {
    use bacnet_transport::sc::ScPeerChainLimit as Limit;
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://hub.example");
    p.sc_mut().assign_identity().unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().into());
    let path = root.path().join("profiles/site.toml");
    let consented = p.link();

    store.save("site", &p, true).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("peer_chain_limit"), "{text}");
    assert_eq!(
        p.transport_args().unwrap().sc_peer_chain_limit,
        Limit::DEFAULT
    );

    let three = Limit::new(3).unwrap();
    p.sc_mut().peer_chain_limit = sc::PeerChainLimit(three);
    store.save("site", &p, false).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("peer_chain_limit = 3"), "{text}");
    assert_eq!(store.load("site").unwrap(), p);
    assert_eq!(p.transport_args().unwrap().sc_peer_chain_limit, three);
    assert_ne!(p.link(), consented, "a new limit is authorized again");

    // Out of range is refused with the range; not a whole number, too.
    for (bad, why) in [
        ("0", "must be from 1 to 16 certificates, got 0"),
        ("17", "must be from 1 to 16 certificates, got 17"),
        ("\"3\"", "peer_chain_limit"),
        ("-1", "peer_chain_limit"),
    ] {
        let line = format!("peer_chain_limit = {bad}");
        std::fs::write(&path, text.replace("peer_chain_limit = 3", &line)).unwrap();
        let error = store.load("site").unwrap_err();
        assert!(error.contains(why), "{bad}: {error}");
    }
    std::fs::write(&path, &text).unwrap();

    // The flag overrides the profile; without it the profile's stands.
    let resolve = |flags: &[&str]| {
        let mut args = vec!["bacnet"];
        args.extend_from_slice(flags);
        args.extend(["tui", "--profile", "site"]);
        let effective = Overrides::from_cli(&cli(&args)).unwrap().resolve(&p);
        effective.unwrap().sc.unwrap().peer_chain_limit.0
    };
    assert_eq!(resolve(&[]), three);
    assert_eq!(
        resolve(&["--sc-peer-chain-limit", "9"]),
        Limit::new(9).unwrap()
    );
    assert!(overrides::has_transport_flags(&cli(&[
        "bacnet",
        "--sc",
        "--sc-peer-chain-limit",
        "4",
        "discover"
    ])));
    let flags = cli(&[
        "bacnet",
        "--sc-peer-chain-limit",
        "3",
        "tui",
        "--profile",
        "site",
    ]);
    let error = Overrides::from_cli(&flags)
        .unwrap()
        .resolve(&Profile::default())
        .unwrap_err();
    assert!(error.contains("SC flags"), "{error}");
}

/// A save whose file went in place but was reported failed (its directory
/// sync failed) can be retried: an edit finds the disk holding exactly
/// what it saves, a creation finds the same text; anything else on disk is
/// still refused.
#[test]
fn a_save_already_in_place_can_be_retried() {
    let root = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let p = sc_profile(files.path(), "wss://127.0.0.1:47808");
    let service = service(root.path(), Overrides::default());
    let Reply::Loaded { profile: saved, .. } = service.save("site", p.clone(), true, None).unwrap()
    else {
        panic!("save replies with the profile");
    };
    let store = Store::new(root.path().into());
    // The retry of a creation, with the same text.
    store.save("site", &saved, true).unwrap();
    let mut edited = saved.clone();
    edited.sc_mut().timeout_ms = 9000;
    // The first attempt's file went in place.
    store.save("site", &edited, false).unwrap();
    service
        .save("site", edited.clone(), false, Some(saved.clone()))
        .unwrap();
    let mut other = edited.clone();
    other.sc_mut().timeout_ms = 7000;
    let refused = service
        .save("site", other.clone(), false, Some(saved))
        .unwrap_err();
    assert!(refused.contains("changed on disk"), "{refused}");
    assert!(
        store.save("site", &other, true).is_err(),
        "never overwritten"
    );
}

/// Submit the editor's profile to `service`.
fn submit(editor: &mut Connection, service: &Service) -> Result<Reply, String> {
    let Some(Command::Profile(Request::Save {
        name,
        profile,
        create,
        previous,
    })) = editor.key(Key::Submit)
    else {
        panic!("the editor saves: {:?}", editor.error);
    };
    service.save(&name, profile, create, previous)
}

/// A new SC profile "site" in the editor, whose first save failed with
/// its file in place (the directory sync failed): the service, the
/// editor after that reply, and the profile written.
fn failed_in_place(root: &Path, files: &Path) -> (Service, Connection, Profile) {
    let (ca, cert, key, _) = pem_files(files);
    let service = service(root, Overrides::default());
    let mut editor = Connection::new(Overrides::default());
    assert!(editor.key(Key::NewSc).is_none());
    editor.fields[0] = "site".into();
    editor.fields[1] = "wss://127.0.0.1:47808".into();
    for (i, path) in [(3, &ca), (4, &cert), (5, &key)] {
        editor.fields[i] = path.display().to_string();
    }
    store::tests::fail_syncs(true);
    let failed = submit(&mut editor, &service);
    store::tests::fail_syncs(false);
    let Ok(Reply::InPlace {
        profile: written,
        error,
    }) = &failed
    else {
        panic!("the file is in place: {failed:?}");
    };
    // The store's own in-place arm, after the publish's directory sync.
    assert!(
        error.starts_with("profile site: the new file is in place"),
        "{error}"
    );
    let written = written.clone();
    editor.reply(failed);
    assert_eq!(editor.screen, Screen::Edit);
    assert!(
        editor
            .error
            .as_deref()
            .is_some_and(|e| e.contains("in place"))
    );
    (service, editor, written)
}

/// A new SC profile whose save fails with its file in place (the
/// directory sync failed) is retried from the same editor state: the
/// editor kept the identity drawn for it, so the retry writes the same
/// text, reports saved, and the file keeps that first identity (#2196).
#[test]
fn a_retried_sc_creation_keeps_its_identity() {
    let root = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let (service, mut editor, written) = failed_in_place(root.path(), files.path());
    let first = uuid_of(&written);

    let retried = submit(&mut editor, &service);
    let Ok(Reply::Loaded { profile, .. }) = &retried else {
        panic!("the retry is saved: {retried:?}");
    };
    assert_eq!(uuid_of(profile), first);
    let on_disk = Store::new(root.path().into()).load("site").unwrap();
    assert_eq!(
        uuid_of(&on_disk),
        first,
        "the file keeps the first identity"
    );
    assert_eq!(
        on_disk.sc.as_ref().unwrap().vmac,
        written.sc.as_ref().unwrap().vmac
    );
}

/// Renamed after a save that went in place, the profile is a second one:
/// it draws an identity of its own instead of the stray file's.
#[test]
fn a_profile_renamed_after_an_in_place_save_draws_its_own_identity() {
    let root = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let (service, mut editor, written) = failed_in_place(root.path(), files.path());
    editor.fields[0] = "other".into();

    let saved = submit(&mut editor, &service);
    let Ok(Reply::Loaded { name, profile, .. }) = &saved else {
        panic!("the renamed profile is saved: {saved:?}");
    };
    assert_eq!(name, "other");
    let (new, old) = (profile.sc.as_ref().unwrap(), written.sc.as_ref().unwrap());
    assert_ne!(new.device_uuid, old.device_uuid, "a UUID of its own");
    assert_ne!(new.vmac, old.vmac, "a VMAC of its own");
    let stray = Store::new(root.path().into()).load("site").unwrap();
    assert_eq!(uuid_of(&stray), uuid_of(&written), "the first file is left");
}

/// A rename that is refused (an invalid name, a name already taken) and
/// then typed back keeps the adopted identity: the save under the first
/// name finds the stray file in place and reports it saved.
#[test]
fn a_refused_rename_typed_back_keeps_the_adopted_identity() {
    let root = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let (service, mut editor, written) = failed_in_place(root.path(), files.path());
    editor.fields[0] = "bad name!".into();
    assert!(editor.key(Key::Submit).is_none(), "an invalid name");
    Store::new(root.path().into())
        .save("taken", &Profile::default(), true)
        .unwrap();
    editor.fields[0] = "taken".into();
    let refused = submit(&mut editor, &service);
    assert!(refused.is_err(), "the name is taken: {refused:?}");
    editor.reply(refused);

    editor.fields[0] = "site".into();
    let saved = submit(&mut editor, &service);
    let Ok(Reply::Loaded { profile, .. }) = &saved else {
        panic!("saved under its first name: {saved:?}");
    };
    assert_eq!(uuid_of(profile), uuid_of(&written));
    assert_eq!(
        profile.sc.as_ref().unwrap().vmac,
        written.sc.as_ref().unwrap().vmac
    );
}
