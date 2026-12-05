//! `control` and `reinit` take the password from `--password-stdin`, or
//! from `BACNET_PASSWORD` for a bare `--password`, as well as from a
//! `--password` value (#2915), from real CLI processes: each reaches a
//! password-protected lab device, a wrong one is refused by the device, an
//! empty or over-long one is refused before anything is sent, and without a
//! flag the exported password is never sent.
#[allow(dead_code)]
mod support;

use std::ffi::OsStr;
use std::fs::File;
use std::net::Ipv4Addr;
use std::process::Output;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bacnet_server::server::{BACnetServer, DccPolicy};
use bacnet_transport::bip::BipTransport;
use support::lab::{lab_database, lab_identity};
use support::unsent::Unsent;
use support::{Files, Process, command};

const PASSWORD: &str = "lab-pass";

async fn lab(reinitialized: Arc<AtomicUsize>) -> (BACnetServer<BipTransport>, String) {
    let server = BACnetServer::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .device(lab_identity(1234))
        .database(lab_database(1234))
        .dcc_policy(DccPolicy::RequirePassword)
        .dcc_password(PASSWORD)
        .reinit_password(PASSWORD)
        .on_reinitialize(move |_, _| {
            reinitialized.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .build()
        .await
        .unwrap();
    let mac = server.local_mac();
    let target = format!("127.0.0.1:{}", u16::from_be_bytes([mac[4], mac[5]]));
    (server, target)
}

/// Where a run takes its password from: a `BACNET_PASSWORD` value for a
/// bare `--password`, standard input's content for `--password-stdin`, or
/// a `BACNET_PASSWORD` value with no flag at all.
#[derive(Clone, Copy)]
enum Source<'a> {
    Env(&'a str),
    Stdin(&'a str),
    EnvWithoutFlag(&'a str),
}

/// Run `bacnet` with `args`, the password coming `from` there.
async fn run(args: &[&str], from: Source<'_>) -> Output {
    let files = Files::new();
    let mut cmd = command();
    cmd.args(args.iter().map(OsStr::new));
    match from {
        Source::Env(value) => {
            cmd.arg("--password").env("BACNET_PASSWORD", value);
        }
        Source::EnvWithoutFlag(value) => {
            cmd.env("BACNET_PASSWORD", value);
        }
        Source::Stdin(input) => {
            cmd.arg("--password-stdin")
                .stdin(File::open(files.write("stdin", input)).unwrap());
        }
    }
    Process::spawn(&mut cmd).output().await
}

/// The device-management line for `command` (`enable` or `warmstart`
/// follows it) at `target`, from `port`.
fn line<'a>(command: &'a str, target: &'a str, port: &'a str) -> Vec<&'a str> {
    let action = if command == "control" {
        "enable"
    } else {
        "warmstart"
    };
    vec![
        "--json",
        "--interface",
        "127.0.0.1",
        "--port",
        port,
        "--allow-write",
        "--yes",
        command,
        target,
        action,
    ]
}

#[tokio::test]
async fn stdin_and_the_environment_reach_a_password_protected_device() {
    let reinitialized = Arc::new(AtomicUsize::new(0));
    let (mut server, target) = lab(reinitialized.clone()).await;
    let right = format!("{PASSWORD}\n");
    for command in ["control", "reinit"] {
        for from in [Source::Env(PASSWORD), Source::Stdin(&right)] {
            let output = run(&line(command, &target, "0"), from).await;
            assert!(
                output.status.success(),
                "{command}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        // A wrong password reaches the device, which refuses it.
        for from in [Source::Env("wrong-pass"), Source::Stdin("wrong-pass\n")] {
            let output = run(&line(command, &target, "0"), from).await;
            assert!(!output.status.success(), "{command}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("password-failure"), "{command}: {stderr}");
            assert!(!stderr.contains("wrong-pass"), "{command}: {stderr}");
        }
    }
    server.stop().await.unwrap();
    assert_eq!(reinitialized.load(Ordering::SeqCst), 2);
}

/// An exported password is not sent unless the command line asks for it:
/// with no flag the device gets no password and refuses the request.
#[tokio::test]
async fn without_a_flag_the_exported_password_is_not_sent() {
    let reinitialized = Arc::new(AtomicUsize::new(0));
    let (mut server, target) = lab(reinitialized.clone()).await;
    for command in ["control", "reinit"] {
        let output = run(
            &line(command, &target, "0"),
            Source::EnvWithoutFlag(PASSWORD),
        )
        .await;
        assert!(!output.status.success(), "{command}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("password-failure"), "{command}: {stderr}");
    }
    server.stop().await.unwrap();
    assert_eq!(reinitialized.load(Ordering::SeqCst), 0);
}

/// An empty or over-long password from either source is a usage error
/// before anything is sent, and the refusal doesn't repeat it.
#[tokio::test]
async fn an_empty_or_over_long_password_from_either_source_sends_nothing() {
    const TWENTY_ONE: &str = "ééééééééééééééééééééé";
    let device = Unsent::new();
    let target = format!("127.0.0.1:{}", device.port());
    let port = device.source_port().to_string();
    let over = format!("{TWENTY_ONE}\n");
    for command in ["control", "reinit"] {
        for (from, diagnostic) in [
            (Source::Env(""), "empty password"),
            (Source::Stdin("\n"), "empty password"),
            (Source::Stdin(""), "ended before a password"),
            (Source::Env(TWENTY_ONE), "20-character limit"),
            (Source::Stdin(&over), "20-character limit"),
        ] {
            let output = run(&line(command, &target, &port), from).await;
            assert_eq!(output.status.code(), Some(2), "{command} {diagnostic}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(diagnostic), "{command}: {stderr}");
            assert!(!stderr.contains("éé"), "the password leaked: {stderr}");
            assert!(output.stdout.is_empty(), "{command} {diagnostic}");
        }
    }
    device.assert_nothing_sent("a refused password");
}
