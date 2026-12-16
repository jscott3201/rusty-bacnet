//! The `[mcp]` table as a server policy, and the first-use authorization.

use super::*;

/// A scripted person at the terminal.
struct Typed {
    interactive: bool,
    answer: Option<&'static str>,
    asked: Vec<String>,
}

impl Confirm for Typed {
    fn interactive(&self) -> bool {
        self.interactive
    }
    fn ask(&mut self, prompt: &str) -> Option<String> {
        self.asked.push(prompt.into());
        self.answer.map(|a| format!("{a}\n"))
    }
}

fn typed(interactive: bool, answer: Option<&'static str>) -> Typed {
    Typed {
        interactive,
        answer,
        asked: Vec::new(),
    }
}

/// Whether the stored profile's consent stands.
fn authorized(store: &Store) -> bool {
    store
        .load("site")
        .unwrap()
        .mcp
        .is_some_and(|mcp| mcp.authorized())
}

fn store_with(section: Option<McpSection>) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    let profile = Profile {
        mcp: section.map(Box::new),
        ..Profile::default()
    };
    store.save("site", &profile, true).unwrap();
    (dir, store)
}

#[test]
fn the_table_becomes_the_policy() {
    let section = McpSection {
        networks: Some(vec![0, 2001]),
        devices: Some(vec!["1000-1999".into(), "5".into()]),
        slow_networks: vec![2001],
        max_rate: Some(10),
        call_budget_s: Some(45),
        ..McpSection::default()
    };
    let mapped = policy(&section, false).unwrap();
    assert_eq!(mapped.networks, Some([0, 2001].into()));
    assert_eq!(mapped.devices, Some(vec![(1000, 1999), (5, 5)]));
    assert_eq!(mapped.rates.global, 10);
    assert_eq!(mapped.rates.principal, Rates::default().principal);
    assert_eq!(mapped.caps.budget, Duration::from_secs(45));
    assert!(!mapped.passive && mapped.slow_networks.contains(&2001));
    assert_eq!(
        policy(&McpSection::default(), true).unwrap(),
        Policy {
            passive: true,
            ..Policy::default()
        }
    );
    let bad = McpSection {
        principal_rate: Some(0),
        ..McpSection::default()
    };
    assert!(policy(&bad, false).unwrap_err().starts_with("[mcp]"));
}

/// The profile name typed at a terminal records consent and the table it
/// covered; anything else, or no terminal, records nothing.
#[test]
fn authorization_needs_a_person_to_type_the_name() {
    let section = McpSection {
        networks: Some(vec![0]),
        ..McpSection::default()
    };
    let (_dir, store) = store_with(Some(section.clone()));
    for mut person in [
        typed(false, Some("site")),
        typed(true, Some("other")),
        typed(true, None),
    ] {
        assert!(authorize(&store, "site", &mut person).is_err());
        assert!(!authorized(&store));
    }
    let mut person = typed(true, Some("site"));
    authorize(&store, "site", &mut person).unwrap();
    assert!(
        person.asked[0].contains("networks: [0]"),
        "{}",
        person.asked[0]
    );
    let stored = *store.load("site").unwrap().mcp.unwrap();
    assert!(stored.authorized_at_unix.is_some());
    assert_eq!(stored.authorized.as_deref(), Some(&section));
}

/// Widening the table after authorizing clears the authorization when the
/// profile is next loaded; narrowing it doesn't.
#[test]
fn widening_reach_needs_authorizing_again() {
    let (_dir, store) = store_with(Some(McpSection {
        networks: Some(vec![0]),
        ..McpSection::default()
    }));
    authorize(&store, "site", &mut typed(true, Some("site"))).unwrap();
    let mut profile = store.load("site").unwrap();
    profile.mcp.as_mut().unwrap().devices = Some(vec!["1-10".into()]);
    store.save("site", &profile, false).unwrap();
    assert!(authorized(&store));
    profile.mcp.as_mut().unwrap().networks = None;
    store.save("site", &profile, false).unwrap();
    assert!(!authorized(&store));
    assert!(unauthorized("site").contains("bacnet mcp authorize --profile site"));
}

/// Raising a rate or a cap, or changing the transport, also needs
/// authorizing again.
#[test]
fn faster_or_another_transport_needs_authorizing_again() {
    let changes: [fn(&mut Profile); 4] = [
        |p| p.mcp.as_mut().unwrap().max_rate = Some(50),
        |p| p.mcp.as_mut().unwrap().call_budget_s = Some(120),
        |p| p.mcp.as_mut().unwrap().page_objects = Some(1000),
        |p| p.bip.as_mut().unwrap().port = 47809,
    ];
    for change in changes {
        let (_dir, store) = store_with(Some(McpSection::default()));
        authorize(&store, "site", &mut typed(true, Some("site"))).unwrap();
        assert!(authorized(&store));
        let mut profile = store.load("site").unwrap();
        change(&mut profile);
        store.save("site", &profile, false).unwrap();
        assert!(!authorized(&store), "{profile:?}");
    }
}

/// #2889: an MCP server takes the peer chain limit from its BACnet/SC
/// profile only (every `mcp` action refuses the flag, args/tests.rs). A
/// limit other than the default is part of the transport a consent covers,
/// so it is authorized again, and it reaches the transport settings the
/// server dials with.
#[test]
fn a_peer_chain_limit_is_authorized_and_reaches_the_server() {
    use crate::tui::profile::sc::PeerChainLimit;
    use bacnet_transport::sc::ScPeerChainLimit;
    let files = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    let mut profile =
        crate::tui::profile::sc_tests::sc_profile(files.path(), "wss://hub.example.com");
    profile.sc_mut().assign_identity().unwrap();
    profile.mcp = Some(Box::default());
    store.save("site", &profile, true).unwrap();
    authorize(&store, "site", &mut typed(true, Some("site"))).unwrap();
    assert!(authorized(&store));

    let three = ScPeerChainLimit::new(3).unwrap();
    let mut profile = store.load("site").unwrap();
    profile.sc_mut().peer_chain_limit = PeerChainLimit(three);
    store.save("site", &profile, false).unwrap();
    assert!(!authorized(&store), "a new limit is authorized again");
    authorize(&store, "site", &mut typed(true, Some("site"))).unwrap();
    assert!(authorized(&store));
    let args = store.load("site").unwrap().transport_args().unwrap();
    assert_eq!(args.sc_peer_chain_limit, three);
}

/// #2855: the hub name check and the hub key pins come from the profile
/// only, as the chain limit does. Turning the check off, and changing the
/// pins, each changes the transport a consent covers, so each is
/// authorized again before an MCP server dials with it.
#[test]
fn a_hub_check_change_is_authorized_again_and_reaches_the_server() {
    use crate::tui::profile::sc::{HubKeyPins, HubNameCheck};
    use bacnet_transport::sc::{ScHubKeyPins, ScHubNameCheck, ScKeyPin};
    let files = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    let mut profile =
        crate::tui::profile::sc_tests::sc_profile(files.path(), "wss://hub.example.com");
    profile.sc_mut().assign_identity().unwrap();
    profile.mcp = Some(Box::default());
    store.save("site", &profile, true).unwrap();
    authorize(&store, "site", &mut typed(true, Some("site"))).unwrap();
    assert!(authorized(&store));

    let mut profile = store.load("site").unwrap();
    profile.sc_mut().hub_name_check = HubNameCheck(ScHubNameCheck::Off);
    store.save("site", &profile, false).unwrap();
    assert!(
        !authorized(&store),
        "turning the check off is authorized again"
    );
    authorize(&store, "site", &mut typed(true, Some("site"))).unwrap();
    assert!(authorized(&store));

    let pins = ScHubKeyPins::new([ScKeyPin::from_sha256([3; 32])]).unwrap();
    let mut profile = store.load("site").unwrap();
    profile.sc_mut().hub_key_pins = HubKeyPins(pins.clone());
    store.save("site", &profile, false).unwrap();
    assert!(!authorized(&store), "a new pin is authorized again");
    authorize(&store, "site", &mut typed(true, Some("site"))).unwrap();
    assert!(authorized(&store));
    let args = store.load("site").unwrap().transport_args().unwrap();
    assert_eq!(args.sc_hub_name_check, ScHubNameCheck::Off);
    assert_eq!(args.sc_hub_key_pins, pins);
}

/// A consent time without the table and transport it covered, as a hand
/// edit might leave, authorizes nothing.
#[test]
fn a_bare_consent_time_authorizes_nothing() {
    let (_dir, store) = store_with(Some(McpSection {
        authorized_at_unix: Some(1),
        ..McpSection::default()
    }));
    assert!(!authorized(&store));
    let stored = store.load("site").unwrap().mcp.unwrap();
    assert_eq!(stored.authorized_at_unix, None, "cleared on load");
}

/// `bacnet mcp` reads `[mcp.plan]` as the TUI's profile load does: a
/// property named by a spelling a later addendum replaced is refused, and
/// the error gives the new one (#2848).
#[test]
fn a_plan_naming_an_old_property_spelling_is_refused_with_the_new_one() {
    use crate::tui::profile::mcp::{McpChoice, McpPlan};
    let section = McpSection {
        mcp_writes: McpChoice::Elicit,
        plan: Some(McpPlan {
            devices: vec!["1201".into()],
            properties: vec!["slave-proxy-enable".into()],
            priority_min: 8,
            priority_max: 16,
            max_writes: 5,
            hours: 1,
            reason: None,
        }),
        ..McpSection::default()
    };
    let workspace = Workspace {
        dir: "/tmp/site".into(),
        profile: Some("site".into()),
        transport: "BIP",
        local: "0.0.0.0:47808".into(),
    };
    let error = write_policy(&section, workspace).unwrap_err();
    assert_eq!(
        error,
        "[mcp.plan] properties: unknown property: 'slave-proxy-enable'; \
         it is now 'subordinate-proxy-enable'"
    );
}

/// `mcp_writes`, `mcp_arm` and `[mcp.plan]` become the write policy, the
/// plan running from the authorization (#2068); authorizing says plainly
/// what a plan lets through without a prompt; and offering writes or
/// changing the plan needs authorizing again.
#[test]
fn writes_and_a_plan_become_the_write_policy() {
    use crate::tui::profile::mcp::{McpChoice, McpPlan};
    let plan = McpPlan {
        devices: vec!["1201".into()],
        properties: vec!["present-value".into()],
        priority_min: 8,
        priority_max: 16,
        max_writes: 50,
        hours: 2,
        reason: Some("commissioning".into()),
    };
    let section = McpSection {
        mcp_writes: McpChoice::Elicit,
        mcp_arm: McpChoice::Elicit,
        plan: Some(plan.clone()),
        authorized_at_unix: Some(1_000),
        ..McpSection::default()
    };
    let workspace = Workspace {
        dir: "/tmp/site".into(),
        profile: Some("site".into()),
        transport: "BIP",
        local: "0.0.0.0:47808".into(),
    };
    let writes = write_policy(&section, workspace.clone()).unwrap();
    assert_eq!(writes.mode, WriteMode::Elicit);
    assert_eq!(writes.arm, ArmMode::Elicit);
    let grant = writes.plan.unwrap();
    assert_eq!(grant.devices, [(1201, 1201)]);
    assert_eq!(grant.priorities, (8, 16));
    assert_eq!(grant.expires_unix, 1_000 + 2 * 3_600);

    let (_dir, store) = store_with(Some(McpSection {
        authorized_at_unix: None,
        ..section.clone()
    }));
    let mut person = typed(true, Some("site"));
    authorize(&store, "site", &mut person).unwrap();
    assert!(
        person.asked[0].contains("WITHOUT ANY PROMPT up to 50 writes"),
        "{}",
        person.asked[0]
    );
    // Authorizing starts the plan's write count at zero (#2159), under the
    // key `serve` computes from the stored profile.
    let site = store.workspace("site").unwrap();
    let stored = store.load("site").unwrap().mcp.unwrap();
    let served = Workspace {
        dir: site.clone(),
        ..workspace.clone()
    };
    let grant = write_policy(&stored, served).unwrap().plan.unwrap();
    assert_eq!(grant.budget_used(&site), Ok(0));
    let mut profile = store.load("site").unwrap();
    let mcp = profile.mcp.as_mut().unwrap();
    mcp.plan.as_mut().unwrap().max_writes = 51;
    store.save("site", &profile, false).unwrap();
    assert!(!authorized(&store), "a changed plan");

    let never = McpSection {
        plan: Some(plan),
        ..McpSection::default()
    };
    assert!(never.validate().is_err(), "a plan needs mcp_writes");
    let offered = McpSection {
        mcp_writes: McpChoice::Elicit,
        ..McpSection::default()
    };
    assert!(offered.raises(&McpSection::default()));
}

/// A future authorization time (a hand edit) can't lengthen a plan; the
/// summary warns when a plan reaches the life-safety priorities, and when
/// writes are listed but nothing can arm them; the audit's local address
/// keeps no credential.
#[test]
fn plans_start_no_later_than_now_and_summaries_warn() {
    use crate::tui::profile::mcp::{McpChoice, McpPlan};
    let plan = McpPlan {
        devices: vec!["1".into()],
        properties: vec!["present-value".into()],
        priority_min: 1,
        priority_max: 16,
        max_writes: 5,
        hours: 1,
        reason: None,
    };
    let future = McpSection {
        mcp_writes: McpChoice::Elicit,
        plan: Some(plan),
        authorized_at_unix: Some(u64::MAX / 2),
        ..McpSection::default()
    };
    let workspace = Workspace {
        dir: "/tmp/site".into(),
        profile: None,
        transport: "BIP",
        local: String::new(),
    };
    let grant = write_policy(&future, workspace).unwrap().plan.unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(grant.expires_unix <= now + 3_600, "{}", grant.expires_unix);
    assert!(summary("site", &future).contains("CAUTION: priority 1, 2, 5"));
    let unarmable = McpSection {
        mcp_writes: McpChoice::Elicit,
        ..McpSection::default()
    };
    assert!(summary("site", &unarmable).contains("refused (not-armed)"));
}

/// The defaults an absent key means agree with the server's.
#[test]
fn the_profile_defaults_are_the_servers() {
    use crate::tui::profile::mcp::{DEFAULT_CAPS, DEFAULT_RATES};
    let (rates, caps) = (Rates::default(), Caps::default());
    assert_eq!(
        DEFAULT_RATES,
        [
            rates.global,
            rates.network,
            rates.slow,
            rates.fast,
            rates.principal,
            rates.burst
        ]
    );
    let size = |n: usize| u64::try_from(n).unwrap();
    assert_eq!(
        DEFAULT_CAPS,
        [
            size(caps.values),
            size(caps.devices),
            size(caps.objects),
            size(caps.text),
            caps.budget.as_secs()
        ]
    );
}

/// `bacnet mcp connect` finds the socket of the profile named, or of the
/// only profile whose listener holds its lock (a stale socket file alone
/// doesn't count), and asks for a name when several are listening.
#[cfg(unix)]
#[test]
fn connect_finds_the_listening_profile() {
    /// A listener's lock on `name`'s workspace, as the TUI holds it.
    fn listen(store: &Store, name: &str) -> std::fs::File {
        let dir = store.workspace(name).unwrap();
        let lock = std::fs::File::create(dir.join(bacnet_mcp::attach::LOCK_FILE)).unwrap();
        lock.try_lock().unwrap();
        lock
    }
    let (_dir, store) = store_with(None);
    store.save("plant", &Profile::default(), true).unwrap();
    let error = attached_socket(&store, None).unwrap_err();
    assert!(error.contains("no TUI is listening"), "{error}");
    let named = attached_socket(&store, Some("plant")).unwrap();
    assert_eq!(
        named,
        store.workspace_path("plant").unwrap().join("mcp.sock")
    );
    assert!(attached_socket(&store, Some("../x")).is_err());
    let stale = store.workspace("plant").unwrap().join("mcp.sock");
    drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
    let error = attached_socket(&store, None).unwrap_err();
    assert!(
        error.contains("no TUI is listening"),
        "a stale socket: {error}"
    );
    let _site = listen(&store, "site");
    let site = store.workspace_path("site").unwrap().join("mcp.sock");
    assert_eq!(attached_socket(&store, None).unwrap(), site);
    let _plant = listen(&store, "plant");
    let error = attached_socket(&store, None).unwrap_err();
    assert!(error.contains("plant, site"), "{error}");
}

/// `--share-port` is a transport flag (#2366): `mcp serve --profile` refuses
/// it, since an authorized profile's transport changes only by editing the
/// profile, whose `share_port` it reads.
#[test]
fn serve_with_a_profile_refuses_the_share_port_flag() {
    let flag = crate::tui::profile::tests::cli(&[
        "bacnet",
        "mcp",
        "serve",
        "--stdio",
        "--profile",
        "site",
        "--share-port",
    ]);
    let (_dir, store) = store_with(None);
    let refused = from_profile(&flag, &store, "site").err();
    assert_eq!(refused.as_deref(), Some(FLAGS_WITH_PROFILE));
}

/// A profile that sets `writes = "never"` and offers agents writes with
/// `mcp_writes = "elicit"` (#2969) is refused before anyone is asked: by
/// `authorize`, which records nothing, and by `serve`, whether or not an
/// earlier release authorized it. The message names both keys. Its
/// workspace isn't made, so nothing was locked or sent. Either change the
/// message gives lets the authorized profile serve as it stands, so the
/// message asks for no new authorization.
#[test]
fn writes_never_refuses_a_profile_that_offers_agents_writes() {
    use crate::tui::profile::Safety;
    let offering = McpSection {
        mcp_writes: McpChoice::Elicit,
        mcp_arm: McpChoice::Elicit,
        ..McpSection::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    let never = |section: McpSection| Profile {
        safety: Safety::READ_ONLY,
        mcp: Some(Box::new(section)),
        ..Profile::default()
    };
    let serve = |store: &Store| {
        let cli = ["bacnet", "mcp", "serve", "--stdio", "--profile", "site"];
        from_profile(&crate::tui::profile::tests::cli(&cli), store, "site").map(|(_, p, _)| p)
    };
    let names_both = |error: &str| {
        for key in [
            "writes = \"never\" in [safety]",
            "mcp_writes = \"elicit\" in [mcp]",
        ] {
            assert!(error.contains(key), "{error}");
        }
        assert!(!error.contains("bacnet mcp authorize"), "{error}");
    };

    store.save("site", &never(offering.clone()), true).unwrap();
    let mut person = typed(true, Some("site"));
    let refused = authorize(&store, "site", &mut person).unwrap_err();
    names_both(&refused.to_string());
    assert!(person.asked.is_empty(), "refused before it asks");
    assert!(!authorized(&store));
    names_both(&serve(&store).unwrap_err());

    // Authorized by a release that didn't look at [safety].
    let mut earlier = never(offering.clone());
    let link = earlier.link();
    earlier.mcp.as_mut().unwrap().authorize(1, link);
    store.save("site", &earlier, false).unwrap();
    assert!(authorized(&store), "its consent still stands");
    names_both(&serve(&store).unwrap_err());
    assert!(!store.workspace_path("site").unwrap().exists());

    // Each of the two changes the message gives lets it serve: without
    // writes, or with them.
    let mut reads = earlier.clone();
    let section = reads.mcp.as_mut().unwrap();
    (section.mcp_writes, section.mcp_arm) = (McpChoice::Never, McpChoice::Never);
    let mut writes = earlier;
    writes.safety = Safety::default();
    for (profile, mode) in [(reads, WriteMode::Never), (writes, WriteMode::Elicit)] {
        store.save("site", &profile, false).unwrap();
        assert_eq!(serve(&store).unwrap().writes.mode, mode);
    }
}

/// A link at `link` to the directory `real`: a symbolic link, or on Windows
/// a junction, which needs no privilege.
fn link_dir(real: &std::path::Path, link: &std::path::Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(real, link).unwrap();
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, real])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

/// `mcp serve` of the authorized profile `site` in `store`, up to its
/// transport: what it would serve, or why it doesn't.
fn serving_site(store: &Store) -> Result<PathBuf, String> {
    let cli = ["bacnet", "mcp", "serve", "--stdio", "--profile", "site"];
    from_profile(&crate::tui::profile::tests::cli(&cli), store, "site").map(|(_, _, dir)| dir)
}

/// The stdio server checks an existing workspace as the TUI's listener does
/// (#2969): one that is a link to somewhere else is refused, saying what to
/// change, with nothing made where it points; the same directory put there
/// itself is served.
#[test]
fn serving_refuses_a_workspace_that_is_a_link() {
    let (_dir, store) = store_with(Some(McpSection::default()));
    authorize(&store, "site", &mut typed(true, Some("site"))).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let workspace = store.workspace_path("site").unwrap();
    std::fs::create_dir_all(workspace.parent().unwrap()).unwrap();
    link_dir(elsewhere.path(), &workspace);

    let error = serving_site(&store).unwrap_err();
    assert!(
        error.contains("symbolic link") && error.contains(&workspace.display().to_string()),
        "{error}"
    );
    assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);

    #[cfg(unix)]
    std::fs::remove_file(&workspace).unwrap();
    #[cfg(windows)]
    std::fs::remove_dir(&workspace).unwrap();
    assert_eq!(serving_site(&store).unwrap(), workspace);
}

/// Authorizing a plan checks the workspace the same way before it starts the
/// plan's write count there (#2969): one that is a link is refused, with no
/// count written where it points and no consent recorded.
#[test]
fn authorizing_a_plan_refuses_a_workspace_that_is_a_link() {
    use crate::tui::profile::mcp::McpPlan;
    let (_dir, store) = store_with(Some(McpSection {
        mcp_writes: McpChoice::Elicit,
        plan: Some(McpPlan {
            devices: vec!["1201".into()],
            properties: vec!["present-value".into()],
            priority_min: 8,
            priority_max: 16,
            max_writes: 5,
            hours: 1,
            reason: None,
        }),
        ..McpSection::default()
    }));
    let elsewhere = tempfile::tempdir().unwrap();
    let workspace = store.workspace_path("site").unwrap();
    std::fs::create_dir_all(workspace.parent().unwrap()).unwrap();
    link_dir(elsewhere.path(), &workspace);

    let error = authorize(&store, "site", &mut typed(true, Some("site"))).unwrap_err();
    assert!(error.to_string().contains("symbolic link"), "{error}");
    assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    assert!(!authorized(&store));
}

/// A workspace of this user's that others may open is narrowed to 0700
/// before the server serves from it, as the TUI's listener narrows it.
#[cfg(unix)]
#[test]
fn serving_narrows_a_loose_workspace() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_dir, store) = store_with(Some(McpSection::default()));
    authorize(&store, "site", &mut typed(true, Some("site"))).unwrap();
    let workspace = store.workspace("site").unwrap();
    let loose = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&workspace, loose).unwrap();
    serving_site(&store).unwrap();
    let mode = std::fs::metadata(&workspace).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700, "{mode:o}");
}
