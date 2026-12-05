//! #2872: the authentication policy as a profile key under `[sc]` and as a
//! flag over a named profile, and its pairing with the key exchange.

use super::sc_tests::sc_profile;
use super::store::Store;
use super::*;
use bacnet_transport::sc::{ScAuthenticationPolicy as Policy, ScKeyExchangePolicy};

fn cli(args: &[&str]) -> crate::args::Cli {
    super::tests::cli(args)
}

/// The default is left out of the file, so an older profile and its MCP
/// consent are unchanged; `ml-dsa-required` is written beside the key
/// exchange it needs, read back, reaches the transport arguments and
/// changes what the consent covered. Another name is refused on load.
#[test]
fn the_authentication_policy_round_trips_through_a_profile() {
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://hub.example");
    p.sc_mut().assign_identity().unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().into());
    let path = root.path().join("profiles/site.toml");

    store.save("site", &p, true).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("authentication"), "{text}");
    assert_eq!(
        p.transport_args().unwrap().sc_authentication,
        Policy::AnySupported
    );

    p.sc_mut().key_exchange = sc::KeyExchange(ScKeyExchangePolicy::HybridRequired);
    let consented = p.link();
    p.sc_mut().authentication = sc::Authentication(Policy::MlDsaRequired);
    store.save("site", &p, false).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("authentication = \"ml-dsa-required\""),
        "{text}"
    );
    assert!(
        text.contains("key_exchange = \"hybrid-required\""),
        "{text}"
    );
    assert_eq!(store.load("site").unwrap(), p);
    let args = p.transport_args().unwrap();
    assert_eq!(args.sc_authentication, Policy::MlDsaRequired);
    assert_eq!(args.sc_key_exchange, ScKeyExchangePolicy::HybridRequired);
    assert_ne!(p.link(), consented, "a new policy is authorized again");

    // A name that is neither of the two is refused, listing them.
    std::fs::write(&path, text.replace("ml-dsa-required", "ml-dsa")).unwrap();
    let error = store.load("site").unwrap_err();
    assert!(
        error.contains("use any-supported, ml-dsa-required"),
        "{error}"
    );
}

/// A profile that sets `ml-dsa-required` without the key exchange it needs
/// is refused when it is validated and when it is loaded, by the key names
/// and by the flags that set them.
#[test]
fn a_profile_pairing_the_policy_with_another_key_exchange_is_refused() {
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://hub.example");
    p.sc_mut().assign_identity().unwrap();
    p.sc_mut().authentication = sc::Authentication(Policy::MlDsaRequired);
    for key_exchange in [
        ScKeyExchangePolicy::PreferHybrid,
        ScKeyExchangePolicy::ClassicalOnly,
    ] {
        p.sc_mut().key_exchange = sc::KeyExchange(key_exchange);
        let error = p.validate().unwrap_err();
        assert!(
            error.contains(
                "authentication = \"ml-dsa-required\" needs key_exchange = \"hybrid-required\""
            ),
            "{error}"
        );
        assert!(
            error.contains(
                "--sc-authentication ml-dsa-required needs --sc-key-exchange hybrid-required"
            ),
            "{error}"
        );
        assert!(
            error.contains(&format!("got key_exchange = \"{key_exchange}\"")),
            "{error}"
        );
    }
    p.sc_mut().key_exchange = sc::KeyExchange(ScKeyExchangePolicy::HybridRequired);
    p.validate().unwrap();

    // A hand-written file is refused the same way.
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().into());
    store.save("site", &p, true).unwrap();
    let path = root.path().join("profiles/site.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        text.replace("key_exchange = \"hybrid-required\"\n", ""),
    )
    .unwrap();
    let error = store.load("site").unwrap_err();
    assert!(error.contains("needs key_exchange"), "{error}");
}

/// `--sc-authentication` overrides the profile's key, and the resolved
/// profile is held to the pairing: the flag alone over a profile with
/// another key exchange is refused, with `--sc-key-exchange` beside it or
/// over a profile that already requires a hybrid it stands. On a named
/// profile that is not an SC one the flag is refused, not dropped.
#[test]
fn the_flag_overrides_the_profile_and_the_result_is_held_to_the_pairing() {
    let files = tempfile::tempdir().unwrap();
    let mut p = sc_profile(files.path(), "wss://hub.example");
    p.sc_mut().assign_identity().unwrap();
    let resolve = |p: &Profile, flags: &[&str]| {
        let mut args = vec!["bacnet"];
        args.extend_from_slice(flags);
        args.extend(["tui", "--profile", "site"]);
        Overrides::from_cli(&cli(&args))
            .unwrap()
            .resolve(p)
            .map(|effective| effective.sc.unwrap().authentication.0)
    };
    assert_eq!(resolve(&p, &[]), Ok(Policy::AnySupported));
    let error = resolve(&p, &["--sc-authentication", "ml-dsa-required"]).unwrap_err();
    assert!(
        error.contains("needs --sc-key-exchange hybrid-required"),
        "{error}"
    );
    assert_eq!(
        resolve(
            &p,
            &[
                "--sc-authentication",
                "ml-dsa-required",
                "--sc-key-exchange",
                "hybrid-required"
            ]
        ),
        Ok(Policy::MlDsaRequired)
    );

    p.sc_mut().key_exchange = sc::KeyExchange(ScKeyExchangePolicy::HybridRequired);
    assert_eq!(
        resolve(&p, &["--sc-authentication", "ml-dsa-required"]),
        Ok(Policy::MlDsaRequired)
    );
    p.sc_mut().authentication = sc::Authentication(Policy::MlDsaRequired);
    assert_eq!(resolve(&p, &[]), Ok(Policy::MlDsaRequired));
    assert_eq!(
        resolve(&p, &["--sc-authentication", "any-supported"]),
        Ok(Policy::AnySupported)
    );
    // Lowering the key exchange under the profile's policy is refused too.
    let error = resolve(&p, &["--sc-key-exchange", "prefer-hybrid"]).unwrap_err();
    assert!(error.contains("needs key_exchange"), "{error}");

    assert!(overrides::has_transport_flags(&cli(&[
        "bacnet",
        "--sc",
        "--sc-authentication",
        "any-supported",
        "discover"
    ])));
    let flags = cli(&[
        "bacnet",
        "--sc-authentication",
        "any-supported",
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
