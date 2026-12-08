//! `sc-check --connect` against a real hub whose certificate names other
//! hosts (#2909): under the hint, a `Names:` line lists the DNS names and IP
//! addresses the certificate carries, at most eight and a count of the rest,
//! each cut at 64 characters and escaped; the JSON carries the same names
//! bounded, as the certificate has them, in `presented`. The names come from
//! a certificate this node refused, so nothing of them reaches the terminal
//! raw or unbounded: not the Names line, not the dial's own detail.
#![cfg(feature = "sc-tls")]
#[allow(dead_code)]
mod support;

use bacnet_test_pki::Spec;
use bacnet_test_pki::Usage::{ClientAuth, ServerAuth};
use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig};
use support::sc::Site;
use support::{Files, Process, bounded, command};

/// What one `sc-check --connect` printed.
struct Run {
    stdout: String,
    stderr: String,
}

/// Run `sc-check --connect` against a hub at 127.0.0.1 whose certificate
/// carries `names`, once as text and once as JSON; each exits 5, and
/// neither prints an escape character anywhere.
async fn check(names: Vec<String>) -> (Run, Run) {
    let site = Site::new();
    let leaf = site.ca.leaf(
        Spec::names(names)
            .common_name("hub elsewhere")
            .usage(ServerAuth),
    );
    let tls =
        ScHubTlsConfig::from_der(vec![site.ca.der()], vec![leaf.der()], leaf.key().der()).unwrap();
    let mut hub = bounded(ScHub::start_with_tls_config(
        "127.0.0.1:0",
        tls,
        [2, 0, 0, 0, 0, 9],
        [9; 16],
        ScHubHandshakeTimeouts::default(),
    ))
    .await
    .unwrap();
    let url = format!("wss://{}", hub.local_addr().unwrap());
    let files = Files::new();
    let node = site.leaf("cli", ClientAuth, None);
    let run = async |json: bool| {
        let mut cmd = command();
        cmd.args(["sc-check", "--connect", "--sc-ca"])
            .arg(files.write("site.pem", site.ca.pem()))
            .arg("--sc-cert")
            .arg(files.write("node.pem", node.pem()))
            .arg("--sc-key")
            .arg(files.write("node.key", node.key().pem()))
            .args(["--sc-url", &url])
            .args(["--sc-vmac", "020000000044"])
            .args(["--sc-device-uuid", "00000000000000000000000000000044"]);
        // Off a terminal the default is JSON.
        cmd.args(["--format", if json { "json" } else { "table" }]);
        let output = Process::spawn(&mut cmd).output().await;
        let run = Run {
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        };
        assert_eq!(output.status.code(), Some(5), "{}", run.stdout);
        for printed in [&run.stdout, &run.stderr] {
            assert!(!printed.contains('\u{1b}'), "{printed:?}");
        }
        run
    };
    let text = run(false).await;
    let json = run(true).await;
    hub.stop().await;
    (text, json)
}

fn doc(run: &Run) -> serde_json::Value {
    serde_json::from_str(&run.stdout).unwrap()
}

/// The names show under the hint, a DNS name quoted and an escape
/// character written as `\u{1b}`, never sent raw; the JSON has them as the
/// certificate does, its own escaping keeping the escape character off the
/// terminal. The dial's detail says which host was dialled and leaves the
/// presented names out.
#[tokio::test]
async fn a_refused_hub_certificates_names_are_listed() {
    let (text, json) = check(vec![
        "hub.elsewhere.example".into(),
        "10.9.8.7".into(),
        "esc\u{1b}[2J.elsewhere.example".into(),
    ])
    .await;
    let text = text.stdout;
    let names = "  Names: \"hub.elsewhere.example\", 10.9.8.7, \
                 \"esc\\u{1b}[2J.elsewhere.example\" (as presented, not verified)\n";
    assert!(text.contains(names), "{text}");
    let hint = text.find("  Hint: ").unwrap();
    assert!(text.find(names).unwrap() > hint, "{text}");
    let detail = text.lines().find(|line| line.starts_with("  Detail: "));
    let detail = detail.unwrap();
    assert!(
        detail.contains(
            "certificate not valid for name \"127.0.0.1\"; the hub's certificate does not \
             name the host dialled (this node's hub name check is required)"
        ),
        "{detail}"
    );
    assert!(!detail.contains(".example"), "{detail}");

    let doc = doc(&json);
    let failure = &doc["connection"]["failure"];
    assert_eq!(failure["summary"], "hub certificate is for another host");
    assert!(!failure["hint"].as_str().unwrap().contains("below"));
    assert_eq!(
        failure["presented"][0]["names"],
        serde_json::json!([
            "hub.elsewhere.example",
            "10.9.8.7",
            "esc\u{1b}[2J.elsewhere.example"
        ])
    );
    assert_eq!(failure["presented"][0]["more_names"], 0);
}

/// Many names show as eight and a count of the rest, and a name past 64
/// characters is cut there, with `…` after it.
#[tokio::test]
async fn many_or_long_names_show_bounded() {
    let label = "b".repeat(60);
    let long = format!("{label}.{label}.{label}.example");
    let mut names = vec![long.clone()];
    names.extend((0..20).map(|i| format!("n{i}.elsewhere.example")));
    let (text, json) = check(names).await;
    let cut: String = long.chars().take(64).collect();
    let line = format!(
        "  Names: \"{cut}\"…, \"n0.elsewhere.example\", \"n1.elsewhere.example\", \
         \"n2.elsewhere.example\", \"n3.elsewhere.example\", \"n4.elsewhere.example\", \
         \"n5.elsewhere.example\", \"n6.elsewhere.example\", and 13 more \
         (as presented, not verified)\n"
    );
    assert!(text.stdout.contains(&line), "{}", text.stdout);

    let doc = doc(&json);
    let presented = &doc["connection"]["failure"]["presented"][0];
    assert_eq!(presented["names"].as_array().unwrap().len(), 8);
    assert_eq!(presented["names"][0], format!("{cut}…"));
    assert_eq!(presented["more_names"], 13);
}

/// A certificate packed with names, each with an escape sequence, prints a
/// bounded report: the library's list of them, tens of kilobytes, is not
/// in it.
#[tokio::test]
async fn a_certificate_packed_with_names_prints_a_bounded_report() {
    let names: Vec<String> = (0..900)
        .map(|n| format!("esc\u{1b}[2J{n:04}.a-label-to-fill-the-certificate.example"))
        .collect();
    let (text, json) = check(names).await;
    for run in [&text, &json] {
        assert!(run.stdout.len() < 8 * 1024, "{}", run.stdout.len());
        assert!(run.stderr.len() < 8 * 1024, "{}", run.stderr.len());
    }
    assert!(text.stdout.contains(", and 892 more"), "{}", text.stdout);
    assert_eq!(
        doc(&json)["connection"]["failure"]["presented"][0]["more_names"],
        892
    );
}
