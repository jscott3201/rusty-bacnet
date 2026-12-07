//! The one-shot `write` and `writem` on a profile, by tier (#2979), from
//! real CLI processes whose stdin is not a terminal: without `--profile`,
//! beside transport flags, on a profile that can't write, for an OS user
//! the ledger can't name, or while another front end holds the profile's
//! workspace, they are refused with status 4 and nothing sent, the refusal
//! naming why; above T1 they need `--accept-tier` (never `--yes`); and what
//! they send is kept in the profile's ledger and audit log as the CLI's
//! writer. A refusal the audit log can't take says why, in either format.
#![cfg(feature = "tui")]
#[allow(dead_code)]
mod support;

use std::net::Ipv4Addr;

use bacnet_server::server::BACnetServer;
use bacnet_tool::safety::audit::Context;
use bacnet_tool::safety::desk::Desk;
use bacnet_tool::safety::ledger::Origin;
use bacnet_transport::bip::BipTransport;
use serde_json::{Value, json};
use support::lab::{lab_database, lab_identity};
use support::profile::{audit, run_in, store, store_text, text, workspace};
use support::unsent::Unsent;

/// The OS user the CLI records as a write's principal.
fn principal() -> String {
    ["USER", "USERNAME"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|user| !user.is_empty()))
        .unwrap_or_else(|| "local-user".into())
}

/// The refusal a run printed: status 4, nothing on stdout, its JSON on
/// stderr.
fn refusal(output: &std::process::Output, what: &str) -> Value {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(4), "{what}: {stderr}");
    assert!(output.stdout.is_empty(), "{what}");
    serde_json::from_slice(&output.stderr).unwrap_or_else(|e| panic!("{what}: {e}: {stderr}"))
}

/// Without `--profile` a write or writem is refused, naming the flag;
/// beside transport flags, or on a profile that is missing, was never
/// authorized, or never writes, it is refused saying so. Nothing is sent.
#[tokio::test]
async fn a_write_needs_a_profile_that_may_write() {
    let device = Unsent::new();
    let (source, target) = (
        device.source_port().to_string(),
        format!("127.0.0.1:{}", device.port()),
    );
    let port = device.source_port();
    let good = store(port, false);
    let write = |profile: Option<&'static str>| {
        let mut args = vec![
            "--json",
            "--allow-write",
            "write",
            &target,
            "av:1",
            "pv",
            "1",
        ];
        args.extend(profile.into_iter().flat_map(|name| ["--profile", name]));
        args
    };
    for command in ["write", "writem"] {
        let args = match command {
            "write" => write(None),
            _ => vec!["--json", "--allow-write", "writem", &target, "av:1", "pv=1"],
        };
        let refused = refusal(&run_in(good.path(), &args).await, command);
        assert_eq!(refused["reason"], "profile-required", "{refused}");
        assert_eq!(refused["missing"], json!(["--profile"]), "{refused}");
        assert_eq!(refused["command"], command, "{refused}");
        assert_eq!(refused["class"], "write", "{refused}");
        device.assert_nothing_sent(command);
    }
    let mut flags = vec!["--port", source.as_str()];
    flags.extend(write(Some("lab")));
    let refused = refusal(&run_in(good.path(), &flags).await, "flags");
    assert_eq!(refused["reason"], "transport-flags", "{refused}");
    let missing = refusal(&run_in(good.path(), write(Some("other"))).await, "other");
    assert_eq!(missing["reason"], "profile-unusable", "{missing}");
    for (config, reason) in [
        (
            store_text(&text(port, "session", false, false)),
            "profile-not-authorized",
        ),
        (
            store_text(&text(port, "never", false, true)),
            "writes-never",
        ),
    ] {
        let refused = refusal(&run_in(config.path(), write(Some("lab"))).await, reason);
        assert_eq!(refused["reason"], reason, "{refused}");
        let message = refused["message"].as_str().unwrap();
        assert!(message.ends_with("nothing was sent"), "{message}");
    }
    device.assert_nothing_sent("a refused profile");
}

async fn lab() -> (BACnetServer<BipTransport>, String) {
    let server = BACnetServer::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .device(lab_identity(1234))
        .database(lab_database(1234))
        .build()
        .await
        .unwrap();
    let mac = server.local_mac();
    let target = format!("127.0.0.1:{}", u16::from_be_bytes([mac[4], mac[5]]));
    (server, target)
}

/// A T2 write off a terminal is refused naming `--accept-tier t2`, `--yes`
/// or not, and a batch with a T3 write in it names `t3`; nothing is
/// written. With the flag it goes: its JSON names its tier and ledger
/// entry, and the profile's ledger and audit log name the CLI's writer.
#[tokio::test]
async fn above_t1_off_a_terminal_needs_accept_tier() {
    let (mut server, target) = lab().await;
    let config = store(0, false);
    let write = |globals: &[&'static str]| {
        let mut args = vec!["--json", "--allow-write"];
        args.extend_from_slice(globals);
        let rest = ["write", &target, "ao:1", "pv", "42@8", "--profile", "lab"];
        args.extend(rest);
        args
    };
    for globals in [&[][..], &["--yes"]] {
        let refused = refusal(&run_in(config.path(), write(globals)).await, "T2");
        assert_eq!(refused["reason"], "tier-not-accepted", "{refused}");
        assert_eq!(refused["missing"], json!(["--accept-tier t2"]), "{refused}");
        assert_eq!(refused["tier"], "T2", "{refused}");
    }
    let batch = [
        "--json",
        "--allow-write",
        "--accept-tier",
        "t2",
        "writem",
        &target,
        "ao:1",
        "pv=41@1",
        "av:1",
        "pv=7",
        "--profile",
        "lab",
    ];
    let refused = refusal(&run_in(config.path(), batch).await, "T3 batch");
    assert_eq!(refused["missing"], json!(["--accept-tier t3"]), "{refused}");
    assert_eq!(refused["tier"], "T3", "{refused}");
    let ledger = workspace(config.path()).join("ledger.json");
    assert!(!ledger.exists(), "nothing written");

    let output = run_in(config.path(), write(&["--accept-tier", "t2"])).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let sent: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(sent["status"], "ok", "{sent}");
    assert_eq!(
        (&sent["device"], &sent["tier"]),
        (&json!(1234), &json!("T2"))
    );
    let result = &sent["results"][0];
    assert_eq!(result["applied"], true, "{sent}");
    let id = result["ledger_id"].as_u64().expect("a ledger entry");
    let file: Value = serde_json::from_slice(&std::fs::read(&ledger).unwrap()).unwrap();
    let entry = &file["entries"][0];
    assert_eq!(entry["id"], id, "{file}");
    assert_eq!(entry["front_end"], "cli", "{file}");
    assert_eq!(entry["principal"], principal(), "{file}");
    let records = audit(config.path());
    let written = records
        .iter()
        .find(|r| r["event"] == "write" && r["outcome"]["result"] == "ack");
    let written = written.unwrap_or_else(|| panic!("{records:?}"));
    assert_eq!(written["front_end"], "cli", "{written}");
    assert_eq!(written["profile"], "lab", "{written}");
    let refused = records
        .iter()
        .filter(|r| r["outcome"]["result"] == "refused");
    assert_eq!(refused.count(), 3, "each refusal audited: {records:?}");
    server.stop().await.unwrap();
}

/// While another front end (here a TUI's desk in this process) holds the
/// profile's workspace, the write is refused before its transport is
/// built: status 4, `workspace-locked`, and nothing leaves its port, not
/// even the read of which device answers at the address. An OS user the
/// ledger can't name is refused as early. The test holds the profile's
/// port as well: a transport built first would fail to bind it and end
/// with another status.
#[tokio::test]
async fn a_held_workspace_or_an_unnamable_user_is_refused_before_the_transport() {
    let device = Unsent::new();
    let target = format!("127.0.0.1:{}", device.port());
    let config = store(device.source_port(), false);
    let write = [
        "--json",
        "--allow-write",
        "write",
        &target,
        "av:1",
        "pv",
        "1",
        "--profile",
        "lab",
    ];
    let context = Context {
        profile: Some("lab".into()),
        transport: "BIP",
        local: "127.0.0.1:47808".into(),
    };
    let claimed = std::net::UdpSocket::bind(("127.0.0.1", device.source_port())).unwrap();
    let dir = workspace(config.path());
    std::fs::create_dir_all(&dir).unwrap();
    let held = Desk::open(Some(&dir), context, Origin::tui());
    assert_eq!(held.missing(), None);
    let refused = refusal(&run_in(config.path(), write).await, "held");
    assert_eq!(refused["reason"], "workspace-locked", "{refused}");
    // Windows can't read a locked file, so there the holder goes unnamed
    // (bacnet_tool::safety::lock).
    let holder = if cfg!(windows) {
        "in use by another bacnet process"
    } else {
        "in use by bacnet tui"
    };
    let message = refused["message"].as_str().unwrap();
    assert!(message.contains(holder), "{message}");
    device.assert_nothing_sent("a held workspace");
    drop(held);

    let mut command = support::command();
    command
        .env("BACNET_CONFIG_DIR", config.path())
        .env("USER", "ops\u{7}")
        .env_remove("USERNAME")
        .args(write);
    let output = support::Process::spawn(&mut command).output().await;
    let refused = refusal(&output, "unnamable");
    assert_eq!(refused["reason"], "principal-unusable", "{refused}");
    device.assert_nothing_sent("an unnamable user");
    drop(claimed);
}

/// A refusal the audit log can't take (its file is a directory here) says
/// so: in JSON in the one line of the refusal, as its `audit` field, and
/// in a table on an `ERROR:` line of its own after the refusal's. Nothing
/// is sent either way.
#[tokio::test]
async fn a_refusal_not_audited_says_why_in_either_format() {
    let device = Unsent::new();
    let target = format!("127.0.0.1:{}", device.port());
    let config = store(device.source_port(), false);
    std::fs::create_dir_all(workspace(config.path()).join("audit.jsonl")).unwrap();
    let write = [
        "--allow-write",
        "write",
        &target,
        "av:1",
        "pv",
        "1",
        "--profile",
        "lab",
    ];
    let json = run_in(config.path(), std::iter::once("--json").chain(write)).await;
    let stderr = String::from_utf8_lossy(&json.stderr);
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    let refused = refusal(&json, "json");
    let why = refused["audit"]
        .as_str()
        .unwrap_or_else(|| panic!("{refused}"));
    assert!(why.contains("no audit log is open"), "{why}");

    let table = ["--format", "table"].into_iter().chain(write);
    let table = run_in(config.path(), table).await;
    let stderr = String::from_utf8_lossy(&table.stderr);
    assert_eq!(table.status.code(), Some(4), "{stderr}");
    assert!(table.stdout.is_empty(), "{stderr}");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 2, "{stderr}");
    assert!(lines.iter().all(|line| line.contains("ERROR:")), "{stderr}");
    let line = lines[1];
    assert!(line.contains("not recorded in the audit log"), "{line}");
    assert!(line.contains("no audit log is open"), "{line}");
    device.assert_nothing_sent("an unaudited refusal");
}
