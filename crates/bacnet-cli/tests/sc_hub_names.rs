//! `sc-check --connect` against a real hub whose certificate names other
//! hosts (#2909): under the hint, a `Names:` line lists the DNS names and IP
//! addresses the certificate carries, at most eight and a count of the rest,
//! each cut at 64 characters and escaped; the JSON carries the same in
//! `presented`. The names come from a certificate this node refused, so
//! they are bounded and escaped as hostile input.
#![cfg(feature = "sc-tls")]
#[allow(dead_code)]
mod support;

use bacnet_test_pki::Spec;
use bacnet_test_pki::Usage::{ClientAuth, ServerAuth};
use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig};
use support::sc::Site;
use support::{Files, Process, bounded, command};

/// Run `sc-check --connect` against a hub at 127.0.0.1 whose certificate
/// carries `names`, once as text and once as JSON; each exits 5.
async fn check(names: Vec<String>) -> (String, serde_json::Value) {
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
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(5), "{stdout}");
        stdout
    };
    let text = run(false).await;
    let doc = serde_json::from_str(&run(true).await).unwrap();
    hub.stop().await;
    (text, doc)
}

/// The names show under the hint, a DNS name quoted and an escape
/// character written as `\u{1b}`, never sent raw; the JSON has them too.
#[tokio::test]
async fn a_refused_hub_certificates_names_are_listed() {
    let (text, doc) = check(vec![
        "hub.elsewhere.example".into(),
        "10.9.8.7".into(),
        "esc\u{1b}[2J.elsewhere.example".into(),
    ])
    .await;
    let names = "  Names: \"hub.elsewhere.example\", 10.9.8.7, \
                 \"esc\\u{1b}[2J.elsewhere.example\" (as presented, not verified)\n";
    assert!(text.contains(names), "{text}");
    let hint = text.find("  Hint: ").unwrap();
    assert!(text.find(names).unwrap() > hint, "{text}");
    let line = text.lines().find(|line| line.starts_with("  Names: "));
    assert!(!line.unwrap().contains('\u{1b}'), "{text:?}");

    let failure = &doc["connection"]["failure"];
    assert_eq!(failure["summary"], "hub certificate is for another host");
    assert_eq!(
        failure["presented"][0]["names"],
        serde_json::json!([
            "\"hub.elsewhere.example\"",
            "10.9.8.7",
            "\"esc\\u{1b}[2J.elsewhere.example\""
        ])
    );
    assert_eq!(failure["presented"][0]["more_names"], 0);
}

/// Many names show as eight and a count of the rest, and a name past 64
/// characters is cut there, with `…` after its quote.
#[tokio::test]
async fn many_or_long_names_show_bounded() {
    let label = "b".repeat(60);
    let long = format!("{label}.{label}.{label}.example");
    let mut names = vec![long.clone()];
    names.extend((0..20).map(|i| format!("n{i}.elsewhere.example")));
    let (text, doc) = check(names).await;
    let cut: String = long.chars().take(64).collect();
    let line = format!(
        "  Names: \"{cut}\"…, \"n0.elsewhere.example\", \"n1.elsewhere.example\", \
         \"n2.elsewhere.example\", \"n3.elsewhere.example\", \"n4.elsewhere.example\", \
         \"n5.elsewhere.example\", \"n6.elsewhere.example\", and 13 more \
         (as presented, not verified)\n"
    );
    assert!(text.contains(&line), "{text}");

    let presented = &doc["connection"]["failure"]["presented"][0];
    assert_eq!(presented["names"].as_array().unwrap().len(), 8);
    assert_eq!(presented["names"][0], format!("\"{cut}\"…"));
    assert_eq!(presented["more_names"], 13);
}
