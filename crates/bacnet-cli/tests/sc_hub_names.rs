//! `sc-check --connect` against a real hub whose certificate names other
//! hosts (#2909): under the hint, a `Names:` line lists the DNS names and IP
//! addresses the certificate carries, at most eight and a count of the rest,
//! each cut at 64 characters and escaped; the dial's own detail lists the
//! first three the same way; the JSON carries the same names bounded, as
//! the certificate has them, in `presented`. The names come from a
//! certificate this node refused, so nothing of them reaches the terminal
//! raw or unbounded.
#![cfg(feature = "sc-tls")]
#[allow(dead_code)]
mod support;

use bacnet_test_pki::Spec;
use bacnet_test_pki::Usage::{ClientAuth, ServerAuth};
use bacnet_transport::sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use support::sc::Site;
use support::{Files, Process, bounded, command};

/// What one `sc-check --connect` printed.
struct Run {
    stdout: String,
    stderr: String,
}

/// The characters no output may hold raw: an escape, a right-to-left
/// override, and the C1 control that opens an escape sequence on some
/// terminals.
const RAW: [char; 3] = ['\u{1b}', '\u{202e}', '\u{9b}'];

/// Run `sc-check --connect` against a hub at 127.0.0.1 whose certificate
/// carries `names`, once as text and once as JSON.
async fn check(names: Vec<String>) -> (Run, Run) {
    let site = Site::new();
    let leaf = site.ca.leaf(
        Spec::names(names)
            .common_name("hub elsewhere")
            .usage(ServerAuth),
    );
    let trust = site.ca.pem();
    dial(&site, vec![leaf.der()], leaf.key().der(), trust).await
}

/// One name of a hand-made Subject Alternative Name extension.
enum San<'a> {
    Dns(&'a str),
    Ip([u8; 4]),
}

/// [`check`] for a hub certificate whose Subject Alternative Name extension
/// is written by hand, so a DNS name can hold any UTF-8, as the TLS
/// library and the inspection read one: the certificate library's own
/// types take ASCII names only. It is issued by a CA of its own, which the
/// node trusts beside the site's.
async fn check_hand_made(names: &[San<'_>]) -> (Run, Run) {
    use rcgen::{
        BasicConstraints, CertificateParams, CustomExtension, DnType, ExtendedKeyUsagePurpose,
        IsCa, Issuer, KeyPair,
    };
    fn tlv(tag: u8, contents: &[u8]) -> Vec<u8> {
        let mut bytes = vec![tag];
        match u16::try_from(contents.len()).unwrap() {
            short @ 0..128 => bytes.push(short as u8),
            long => bytes.extend([0x82, (long >> 8) as u8, long as u8]),
        }
        bytes.extend(contents);
        bytes
    }
    let site = Site::new();
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "hand-made names CA");
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::from_params(&ca_params, &ca_key);

    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params
        .distinguished_name
        .push(DnType::CommonName, "hub elsewhere");
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let general_names: Vec<u8> = names
        .iter()
        .flat_map(|name| match name {
            San::Dns(text) => tlv(0x82, text.as_bytes()),
            San::Ip(octets) => tlv(0x87, octets),
        })
        .collect();
    params
        .custom_extensions
        .push(CustomExtension::from_oid_content(
            &[2, 5, 29, 17],
            tlv(0x30, &general_names),
        ));
    let leaf = params.signed_by(&key, &issuer).unwrap();
    let trust = format!("{}{}", site.ca.pem(), ca.pem());
    let key = PrivatePkcs8KeyDer::from(key.serialize_der()).into();
    dial(&site, vec![leaf.der().clone()], key, trust).await
}

/// Run `sc-check --connect`, trusting `trust`, against a hub at 127.0.0.1
/// presenting `chain`, once as text and once as JSON; each exits 5, and
/// neither prints a character of [`RAW`] anywhere.
async fn dial(
    site: &Site,
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    trust: String,
) -> (Run, Run) {
    let tls = ScHubTlsConfig::from_der(vec![site.ca.der()], chain, key).unwrap();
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
            .arg(files.write("site.pem", &trust))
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
            assert!(!printed.contains(RAW), "{printed:?}");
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

/// The names show under the hint, a DNS name quoted and an escape, a
/// right-to-left override and a C1 control written as `\u{..}`, never sent
/// raw; the dial's detail says which host was dialled and lists the first
/// three names the same way. The JSON has them as the certificate does,
/// its writer escaping each of those characters, so stdout holds none of
/// them and a JSON reader reads the names back exactly.
#[tokio::test]
async fn a_refused_hub_certificates_names_are_listed() {
    let hostile = "bidi\u{202e}csi\u{9b}[2J.elsewhere.example";
    let (text, json) = check_hand_made(&[
        San::Dns("hub.elsewhere.example"),
        San::Ip([10, 9, 8, 7]),
        San::Dns("esc\u{1b}[2J.elsewhere.example"),
        San::Dns(hostile),
    ])
    .await;
    let text = text.stdout;
    let names = "  Names: \"hub.elsewhere.example\", 10.9.8.7, \
                 \"esc\\u{1b}[2J.elsewhere.example\", \
                 \"bidi\\u{202e}csi\\u{9b}[2J.elsewhere.example\" (as presented, not verified)\n";
    assert!(text.contains(names), "{text}");
    let hint = text.find("  Hint: ").unwrap();
    assert!(text.find(names).unwrap() > hint, "{text}");
    let detail = text.lines().find(|line| line.starts_with("  Detail: "));
    let detail = detail.unwrap();
    assert!(
        detail.contains(
            "certificate not valid for name \"127.0.0.1\"; the hub's certificate does not \
             name the host dialled (this node's hub name check is required); it names \
             \"hub.elsewhere.example\", 10.9.8.7, \"esc\\u{1b}[2J.elsewhere.example\", and 1 more"
        ),
        "{detail}"
    );

    assert!(!json.stdout.contains(RAW), "{}", json.stdout);
    let written = ["bidi", "u202ecsi", "u009b[2J"].join("\\");
    assert!(json.stdout.contains(&written), "{}", json.stdout);
    let doc = doc(&json);
    let failure = &doc["connection"]["failure"];
    assert_eq!(failure["summary"], "hub certificate is for another host");
    assert!(!failure["hint"].as_str().unwrap().contains("below"));
    let name = |name: &str| serde_json::json!({ "name": name, "cut": false });
    assert_eq!(
        failure["presented"][0]["names"],
        serde_json::json!([
            name("hub.elsewhere.example"),
            name("10.9.8.7"),
            name("esc\u{1b}[2J.elsewhere.example"),
            name(hostile),
        ])
    );
    assert_eq!(failure["presented"][0]["more_names"], 0);
}

/// Many names show as eight and a count of the rest, and a name past 64
/// characters is cut there, with `…` after it on screen and the cut
/// flagged beside it in the JSON.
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
    let detail = format!(
        "it names \"{cut}\"…, \"n0.elsewhere.example\", \"n1.elsewhere.example\", and 18 more"
    );
    assert!(text.stdout.contains(&detail), "{}", text.stdout);

    let doc = doc(&json);
    let presented = &doc["connection"]["failure"]["presented"][0];
    assert_eq!(presented["names"].as_array().unwrap().len(), 8);
    assert_eq!(
        presented["names"][0],
        serde_json::json!({ "name": cut, "cut": true })
    );
    assert_eq!(
        presented["names"][1],
        serde_json::json!({ "name": "n0.elsewhere.example", "cut": false })
    );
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
    // The detail's three, and its count of the rest.
    assert!(text.stdout.contains(", and 897 more"), "{}", text.stdout);
    assert_eq!(
        doc(&json)["connection"]["failure"]["presented"][0]["more_names"],
        892
    );
}
