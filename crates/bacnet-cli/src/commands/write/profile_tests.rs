//! The profile a one-shot write runs on (#2979): what is refused before
//! anything is sent, each naming why, and what an authorized profile gives:
//! its workspace taken, under its lock, before any transport is built.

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
    loaded_as(args, dir, "ops")
}

/// [`loaded`], written as `principal`.
fn loaded_as(
    args: &'static [&'static str],
    dir: &std::path::Path,
    principal: &str,
) -> Result<Option<Box<WriteProfile>>, (Reason, Vec<&'static str>)> {
    let mut cli = parsed(args);
    let root = dir.to_owned();
    match load(&mut cli, || Ok(Store::new(root)), principal.into()) {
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
/// a write loads nothing, nor does a `file-write` or a `delete-object` that
/// names none.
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
    // Its desk lets the workspace go once dropped.
    drop(profile);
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
    // A `file-write` loads one only when it names one (#3117).
    let bare = &[
        "bacnet",
        "--allow-write",
        "file-write",
        "10.0.0.1",
        "8",
        "in.bin",
    ];
    assert!(loaded(bare, dir.path()).unwrap().is_none());
    let file_write = &[
        "bacnet",
        "--allow-write",
        "file-write",
        "10.0.0.1",
        "8",
        "in.bin",
        "--profile",
        "lab",
    ];
    assert!(loaded(file_write, dir.path()).unwrap().is_some());
    // So does a `delete-object` (#3130).
    let bare = &[
        "bacnet",
        "--allow-write",
        "delete-object",
        "10.0.0.1",
        "file:8",
    ];
    assert!(loaded(bare, dir.path()).unwrap().is_none());
    let delete_object = &[
        "bacnet",
        "--allow-write",
        "delete-object",
        "10.0.0.1",
        "file:8",
        "--profile",
        "lab",
    ];
    assert!(loaded(delete_object, dir.path()).unwrap().is_some());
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
    // So is each step of `sc-cert`, from its first release (#2852, #3110).
    let steps: [&'static [&'static str]; 2] = [
        &["bacnet", "sc-cert", "activate", "10.0.0.1", "2"],
        &["bacnet", "sc-cert", "validate", "10.0.0.1", "2"],
    ];
    for step in steps {
        assert_eq!(
            loaded(step, good.path()).unwrap_err(),
            (Reason::ProfileRequired, vec!["--profile"])
        );
    }
    let sc_cert = &[
        "bacnet",
        "sc-cert",
        "activate",
        "10.0.0.1",
        "2",
        "--profile",
        "lab",
    ];
    assert!(loaded(sc_cert, good.path()).unwrap().is_some());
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
    let flags = &[
        "bacnet",
        "--allow-write",
        "--port",
        "47809",
        "delete-object",
        "10.0.0.1",
        "file:8",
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

/// The workspace is taken as the profile loads, before any transport is
/// built: while the write holds it the TUI can't, and while the TUI holds
/// it the write is refused, with nothing sent and the refusal audited as
/// the CLI's.
#[test]
fn the_workspace_is_taken_as_the_profile_loads() {
    use bacnet_tool::safety::audit::Context;
    use bacnet_tool::safety::desk::Desk;
    use bacnet_tool::safety::ledger::Origin;
    use bacnet_types::sync::MutexExt;
    let session = Safety::default();
    let dir = store(true, session.clone(), session);
    let workspace = dir.path().join("workspaces").join("lab");
    let tui = || {
        let context = Context {
            profile: Some("lab".into()),
            transport: "BIP",
            local: "127.0.0.1:47808".into(),
        };
        Desk::open(Some(&workspace), context, Origin::tui())
    };
    let profile = loaded(WRITE, dir.path()).unwrap().expect("loaded");
    let held = profile
        .desk
        .locked()
        .as_ref()
        .map(|desk| desk.missing().is_none());
    assert_eq!(held, Some(true), "the write holds the workspace");
    let refused = tui();
    // Windows can't read a locked file, so there the holder goes unnamed
    // (bacnet_tool::safety::lock).
    let holder = if cfg!(windows) {
        "in use by another bacnet process"
    } else {
        "in use by bacnet cli"
    };
    assert!(
        refused.missing().is_some_and(|why| why.contains(holder)),
        "{:?}",
        refused.missing()
    );
    drop((profile, refused));
    let holding = tui();
    assert_eq!(holding.missing(), None);
    assert_eq!(
        loaded(WRITE, dir.path()).unwrap_err(),
        (Reason::WorkspaceLocked, vec![])
    );
    let audit = std::fs::read_to_string(workspace.join("audit.jsonl")).unwrap();
    let records: Vec<serde_json::Value> = audit
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let refusal = records
        .iter()
        .find(|r| r["front_end"] == "cli")
        .expect("audited");
    assert_eq!(
        refusal["outcome"]["why"]["reason"], "workspace-locked",
        "{refusal}"
    );
}

/// An OS user the write ledger can't name (a control character, or over
/// 256 bytes) is refused before the workspace is touched, as the MCP
/// server refuses to start for one (#2988).
#[test]
fn a_principal_the_ledger_cant_name_is_refused() {
    let session = Safety::default();
    let dir = store(true, session.clone(), session);
    for principal in ["ops\u{7}".to_string(), "x".repeat(257)] {
        assert_eq!(
            loaded_as(WRITE, dir.path(), &principal).unwrap_err(),
            (Reason::PrincipalUnusable, vec![]),
            "{principal:?}"
        );
    }
    let audit = dir
        .path()
        .join("workspaces")
        .join("lab")
        .join("audit.jsonl");
    assert!(!audit.exists(), "the workspace was not opened");
    assert!(loaded_as(WRITE, dir.path(), "ops").is_ok());
}

#[path = "profile_lend_tests.rs"]
mod lend;
