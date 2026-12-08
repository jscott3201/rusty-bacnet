//! The connection doctor after a real dial refused because the hub's
//! certificate names other hosts (#2909): a Names line under the hint lists
//! the DNS names and IP addresses the certificate carries, at most eight
//! and a count of the rest, each cut and escaped, since a refused hub's
//! certificate is hostile input. The dial's own text, which the doctor, the
//! link and the log show, lists the first three the same way and counts the
//! rest.

use bacnet_test_pki::{Spec, Usage};
use bacnet_transport::sc::{ScCertificateRejection, ScTlsFailure};

use super::sc_hub::{Site, client_leaf, presenting, refused};
use super::*;
use crate::sc_doctor::{Fault, Phase};
use crate::tui::app::Link;

/// The text the session kept of the refused dial: the doctor's detail and
/// the link's failure. The screen drops control characters as it draws, so
/// what it shows proves nothing; these are what every view draws from.
fn kept_texts(app: &App) -> Vec<String> {
    let doctor = &app.sc.failure.as_ref().unwrap().failure.detail;
    let Link::Failed(link) = &app.link else {
        panic!("the link must have failed");
    };
    vec![doctor.clone(), link.summary.clone(), link.detail.clone()]
}

/// Each kept text holds no control character and is short; the doctor's
/// says the certificate does not name the host dialled (127.0.0.1) and
/// lists the names as `listed`.
fn assert_kept_texts_bounded(app: &App, listed: &str) {
    for text in kept_texts(app) {
        assert!(!text.chars().any(char::is_control), "{text:?}");
        assert!(text.len() < 1024, "{}", text.len());
    }
    let doctor = &kept_texts(app)[0];
    assert!(
        doctor.contains(
            "certificate not valid for name \"127.0.0.1\"; the hub's certificate does not name \
             the host dialled"
        ),
        "{doctor}"
    );
    assert!(doctor.contains(listed), "{doctor}");
}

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
    let (app, text) = refused_on_the_name(vec![
        "hub.elsewhere.example".into(),
        "10.9.8.7".into(),
        "esc\u{1b}[2J.elsewhere.example".into(),
    ])
    .await;
    let flat = squeezed(&text);
    assert!(flat.contains("Dialanameitcarries"), "{text}");
    let names = "Names\"hub.elsewhere.example\",10.9.8.7,\"esc\\u{1b}[2J.elsewhere.example\"";
    assert!(flat.contains(&squeezed(names)), "{text}");
    // The Names line's own text is escaped before the screen sees it.
    let shown = app.sc.failure.as_ref().unwrap().failure.mismatched_names();
    let shown = shown.expect("names").to_string();
    assert!(
        shown.contains("\"esc\\u{1b}[2J.elsewhere.example\""),
        "{shown}"
    );
    assert!(!shown.chars().any(char::is_control), "{shown:?}");
    assert_kept_texts_bounded(
        &app,
        "it names \"hub.elsewhere.example\", 10.9.8.7, \"esc\\u{1b}[2J.elsewhere.example\"",
    );
}

/// A certificate packed with names, each with an escape sequence: the dial's
/// kept text stays short, and the Names line shows eight and a count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_certificate_packed_with_names_keeps_the_text_short() {
    let names = (0..900)
        .map(|n| format!("esc\u{1b}[2J{n:04}.a-label-to-fill-the-certificate.example"))
        .collect();
    let (app, _) = refused_on_the_name(names).await;
    let shown = app.sc.failure.as_ref().unwrap().failure.mismatched_names();
    let shown = shown.expect("names");
    assert_eq!((shown.names.len(), shown.more), (8, 892));
    assert!(shown.to_string().len() < 1024, "{shown}");
    let name = |n: &str| format!("\"esc\\u{{1b}}[2J{n}.a-label-to-fill-the-certificate.example\"");
    let listed = format!(
        "it names {}, {}, {}, and 897 more",
        name("0000"),
        name("0001"),
        name("0002")
    );
    assert_kept_texts_bounded(&app, &listed);
    for text in kept_texts(&app) {
        assert!(!text.contains("0003.a-label"), "{text}");
    }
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
    assert_eq!((shown.names.len(), shown.more), (8, 13), "{shown:?}");
    let cut: String = long.chars().take(64).collect();
    assert_eq!(shown.names[0].to_string(), format!("\"{cut}\"…"));
    assert_eq!(shown.names[7].to_string(), "\"n6.elsewhere.example\"");
    let flat = squeezed(&text);
    assert!(
        flat.contains(&squeezed(&format!(
            "Names\"{cut}\"…,\"n0.elsewhere.example\""
        ))),
        "{text}"
    );
    assert!(flat.contains("n6.elsewhere.example,and13more"), "{text}");
}
