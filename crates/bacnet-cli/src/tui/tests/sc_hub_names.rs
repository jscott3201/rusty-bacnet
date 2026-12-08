//! The connection doctor after a real dial refused because the hub's
//! certificate names other hosts (#2909): a Names line under the hint lists
//! the DNS names and IP addresses the certificate carries, at most eight
//! and a count of the rest, each cut and escaped, since a refused hub's
//! certificate is hostile input.

use bacnet_test_pki::{Spec, Usage};
use bacnet_transport::sc::{ScCertificateRejection, ScTlsFailure};

use super::sc_hub::{Site, client_leaf, presenting, refused};
use super::*;
use crate::sc_doctor::{Fault, Phase};

/// `text` without white space, borders and the frame's quotes, so a note
/// wrapped over rows reads as one run.
fn squeezed(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace() && !"│┌┐└┘─├┤\"".contains(*ch))
        .collect()
}

/// The SC screen at 120x40, on the doctor the failure opened.
fn doctor_text(app: &mut App) -> String {
    press(app, KeyCode::Char('5'));
    let text = screen(app, 120, 40);
    assert!(text.contains("[FAIL] TLS"), "{text}");
    text
}

/// A hub dialled at 127.0.0.1 whose certificate carries `names`, refused on
/// the name: the doctor's failure and its text.
async fn refused_on_the_name(names: Vec<String>) -> (App, String) {
    let site = Site::new("tui names CA");
    let node = client_leaf(&site);
    let hub = site.ca.leaf(
        Spec::names(names)
            .common_name("hub elsewhere")
            .usage(Usage::ServerAuth),
    );
    let (url, task) = presenting(&hub).await;
    let mut app = refused(&site, &node, &url).await;
    task.abort();
    let last = app.sc.failure.as_ref().unwrap();
    assert_eq!(
        last.failure.fault,
        Fault::Tls(ScTlsFailure::PeerCertificate(
            ScCertificateRejection::NameMismatch
        )),
        "{}",
        last.failure.detail
    );
    assert_eq!(last.diagnosis.failed, Some(Phase::Tls));
    let text = doctor_text(&mut app);
    (app, text)
}

/// The names the certificate carries show under the hint, the DNS names
/// quoted and an escape character written as `\u{1b}`, never sent raw to
/// the terminal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_doctor_lists_the_names_the_hub_certificate_carries() {
    let (_, text) = refused_on_the_name(vec![
        "hub.elsewhere.example".into(),
        "10.9.8.7".into(),
        "esc\u{1b}[2J.elsewhere.example".into(),
    ])
    .await;
    let flat = squeezed(&text);
    assert!(flat.contains("namesitcarriesarelistedbelow"), "{text}");
    let names = "Names\"hub.elsewhere.example\",10.9.8.7,\"esc\\u{1b}[2J.elsewhere.example\"";
    assert!(flat.contains(&squeezed(names)), "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
}

/// Many names show as eight and a count of the rest; a name past 64
/// characters is cut there, with `…` after its quote.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn many_or_long_names_show_bounded() {
    let label = "a".repeat(60);
    let long = format!("{label}.{label}.{label}.example");
    let mut names = vec![long.clone()];
    names.extend((0..20).map(|i| format!("n{i}.elsewhere.example")));
    let (app, text) = refused_on_the_name(names).await;
    let shown = app.sc.failure.as_ref().unwrap().failure.mismatched_names();
    let shown = shown.expect("names").clone();
    assert_eq!((shown.shown.len(), shown.more), (8, 13), "{shown:?}");
    let cut: String = long.chars().take(64).collect();
    assert_eq!(shown.shown[0], format!("\"{cut}\"…"));
    assert_eq!(shown.shown[7], "\"n6.elsewhere.example\"");
    let flat = squeezed(&text);
    assert!(
        flat.contains(&squeezed(&format!(
            "Names\"{cut}\"…,\"n0.elsewhere.example\""
        ))),
        "{text}"
    );
    assert!(flat.contains("n6.elsewhere.example,and13more"), "{text}");
}
