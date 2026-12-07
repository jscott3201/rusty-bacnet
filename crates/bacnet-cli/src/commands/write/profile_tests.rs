//! The profile a one-shot write runs on (#2979): what is refused before
//! anything is sent, each naming why, and what an authorized profile gives.

use clap::{CommandFactory, FromArgMatches};

use super::*;
use crate::core::guard::Reason;
use crate::tui::profile::{Profile, Safety};

/// The command line `args`, parsed as `main` parses it.
fn parsed(args: &'static [&'static str]) -> Cli {
    crate::parse_on_large_stack(move || {
        let mut matches = Cli::command().try_get_matches_from(args).unwrap();
        let explicit = crate::args::capture_sources(&matches).unwrap();
        let name = matches.subcommand_name().map(str::to_owned);
        let mut cli = Cli::from_arg_matches_mut(&mut matches).unwrap();
        cli.explicit_args = explicit;
        cli.command_name = name;
        cli
    })
}

/// A store holding the B/IP profile `lab` on loopback, `authorized` or
/// not, with `safety` as its write policy now and `covered` as the policy
/// its authorization covered.
fn store(authorized: bool, safety: Safety, covered: Safety) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut profile = Profile::default();
    profile.bip_mut().interface = std::net::Ipv4Addr::LOCALHOST;
    profile.safety = safety;
    if authorized {
        profile.authorized_at_unix = Some(1_794_000_000);
        profile.authorized_safety = Some(covered);
    }
    Store::new(dir.path().to_owned())
        .save("lab", &profile, true)
        .unwrap();
    dir
}

const WRITE: &[&str] = &[
    "bacnet",
    "--allow-write",
    "write",
    "10.0.0.1",
    "av:1",
    "pv",
    "1",
    "--profile",
    "lab",
];

/// [`load`] of `args` from the store in `dir`: the refusal's reason and
/// the flags it names, or the profile loaded.
fn loaded(
    args: &'static [&'static str],
    dir: &std::path::Path,
) -> Result<Option<Box<WriteProfile>>, (Reason, Vec<&'static str>)> {
    let mut cli = parsed(args);
    let root = dir.to_owned();
    match load(&mut cli, || Ok(Store::new(root))) {
        Ok(()) => Ok(cli.write_profile),
        Err(refusal) => {
            assert!(
                refusal.message.ends_with("; nothing was sent"),
                "{}",
                refusal.message
            );
            Err((refusal.reason, refusal.missing))
        }
    }
}

/// An authorized profile that allows write sessions gives its workspace
/// (made if missing), its danger and its transport; a command that isn't
/// a write loads nothing.
#[test]
fn an_authorized_profile_gives_its_workspace_and_transport() {
    let dangerous = Safety {
        dangerous: true,
        ..Safety::default()
    };
    let dir = store(true, dangerous.clone(), dangerous);
    let profile = loaded(WRITE, dir.path()).unwrap().expect("loaded");
    let workspace = &profile.workspace;
    assert_eq!(workspace.name, "lab");
    assert_eq!(workspace.dir, dir.path().join("workspaces").join("lab"));
    assert!(workspace.dir.is_dir());
    assert!(workspace.dangerous);
    assert_eq!(workspace.transport, "BIP");
    assert_eq!(profile.args.interface, std::net::Ipv4Addr::LOCALHOST);
    let writem = &[
        "bacnet",
        "writem",
        "10.0.0.1",
        "av:1",
        "pv=1",
        "--profile",
        "lab",
    ];
    assert!(loaded(writem, dir.path()).unwrap().is_some());
    let read = &["bacnet", "read", "10.0.0.1", "av:1", "pv"];
    assert!(loaded(read, dir.path()).unwrap().is_none());
}

/// Refused before anything is sent: no `--profile` (naming it), transport
/// flags beside one, a profile that isn't there, one never authorized or
/// authorized for less than its policy now, and one that never writes.
#[test]
fn each_unusable_profile_is_refused_with_why() {
    let session = Safety::default();
    let good = store(true, session.clone(), session.clone());
    let no_profile = &[
        "bacnet",
        "--allow-write",
        "write",
        "10.0.0.1",
        "av:1",
        "pv",
        "1",
    ];
    assert_eq!(
        loaded(no_profile, good.path()).unwrap_err(),
        (Reason::ProfileRequired, vec!["--profile"])
    );
    let flags = &[
        "bacnet",
        "--allow-write",
        "--port",
        "47809",
        "write",
        "10.0.0.1",
        "av:1",
        "pv",
        "1",
        "--profile",
        "lab",
    ];
    assert_eq!(
        loaded(flags, good.path()).unwrap_err(),
        (Reason::TransportFlags, vec![])
    );
    let other = &[
        "bacnet",
        "--allow-write",
        "write",
        "10.0.0.1",
        "av:1",
        "pv",
        "1",
        "--profile",
        "other",
    ];
    assert_eq!(
        loaded(other, good.path()).unwrap_err(),
        (Reason::ProfileUnusable, vec![])
    );
    let never_authorized = store(false, session.clone(), session.clone());
    // Authorized while it never wrote; a load drops that once it may.
    let raised = store(true, session.clone(), Safety::READ_ONLY);
    for dir in [&never_authorized, &raised] {
        assert_eq!(
            loaded(WRITE, dir.path()).unwrap_err(),
            (Reason::ProfileNotAuthorized, vec![])
        );
    }
    let never = Safety::READ_ONLY;
    let read_only = store(true, never.clone(), never);
    assert_eq!(
        loaded(WRITE, read_only.path()).unwrap_err(),
        (Reason::WritesNever, vec![])
    );
}
