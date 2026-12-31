//! A File a BACnet/SC port of the device keeps a certificate in is for a
//! person only from the one-shot CLI too (#3117), on the in-memory site,
//! the device at revision 24 with its port naming Files 5 to 7: `write` of
//! File_Size to one goes at a terminal alone, once the instance is typed,
//! never on `--accept-tier`, and to File 8, which the port doesn't name,
//! it is T3 as before. `file-write` sends nothing to one, naming `sc-cert
//! stage`, and writes File 8; on a device whose ports can't be read it
//! writes a File only for a person on a profile, recorded first. On paused
//! time.

use std::path::Path;
use std::time::Duration;

use bacnet_client::client::{BACnetClient, ClientConfig, ClientOptions, NetworkNumberSource};
use bacnet_ops::DeviceAddress;
use bacnet_tool::safety::audit::testing::{fail_records, write_records};
use bacnet_tool::safety::certs::{CERTIFICATE_FILE, REFUSED, SILENT};
use bacnet_tool::safety::{Outcome, Tier};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;

use super::cli_sc_cert::sc_site;
use serde_json::Value;

use super::cli_writes::{one_shot, refusal, request, workspace, wrote};
use super::site::{Quirks, Site, hub_port};
use super::writes::{LAB, LAB_MAC, audit, writes_sent};
use crate::commands::file::{FileWrite, unrecorded};
use crate::commands::write::desk::{Asked, open};
use crate::commands::write::file_write::send;
use crate::core::guard::tier_tests::Typed;
use crate::core::guard::{Reason, Refusal};
use crate::destination::{Destination, resolve};
use crate::heap::boxed;
use crate::output::OutputFormat;

/// The requests one read of a silent device sends: the first, and the
/// client's three retries.
pub(super) const REQUESTS: u8 = 4;

/// The reads of a silent device before a person who doesn't confirm: its
/// ports, whose first request ends them, and which device it is.
pub(super) const DECLINED: u8 = 2;

/// The same for a person who does, after which the ports are read again.
pub(super) const CONFIRMED: u8 = DECLINED + 1;

/// AtomicWriteFile's service choice.
const ATOMIC_WRITE_FILE: u8 = 7;

/// File `instance`'s File_Size set to 0.
fn emptied(instance: u32) -> Asked {
    Asked {
        object: ObjectIdentifier::new(ObjectType::FILE, instance).unwrap(),
        property: PropertyIdentifier::FILE_SIZE,
        index: None,
        value: "0".into(),
        priority: None,
    }
}

/// Off a terminal, File_Size to a File the port names is refused as for a
/// person only, saying why, even with `--accept-tier t3`, and nothing is
/// written; to File 8 it goes at T3 on `--accept-tier t3`. At a terminal
/// it goes once the instance is typed.
#[tokio::test(start_paused = true)]
async fn file_size_to_a_certificate_file_goes_at_a_terminal_alone() {
    let dir = tempfile::tempdir().unwrap();
    let site = sc_site(false, Quirks::default()).await;
    let client = one_shot(&site).await;
    let mut piped = Typed::new(false, &[]);
    let asked = request(vec![emptied(5)], Some(Tier::T3), true);
    let refused = refusal(wrote(&client, dir.path(), false, asked, &mut piped).await);
    assert_eq!(refused.reason, Reason::PersonOnly);
    let message = &refused.message;
    assert!(
        message.contains("file-size is for a person only"),
        "{message}"
    );
    assert!(message.contains(CERTIFICATE_FILE), "{message}");
    assert_eq!(writes_sent(&site), 0);

    let asked = request(vec![emptied(8)], Some(Tier::T3), true);
    let done = wrote(&client, dir.path(), false, asked, &mut piped).await;
    assert_eq!(done.unwrap().tier, Tier::T3);
    assert_eq!(writes_sent(&site), 1);
    assert!(piped.prompts.is_empty(), "nothing asked");

    let mut typed = Typed::new(true, &["100"]);
    let asked = request(vec![emptied(5)], Some(Tier::T3), false);
    let done = wrote(&client, dir.path(), false, asked, &mut typed).await;
    assert_eq!(done.unwrap().tier, Tier::T3);
    assert_eq!(typed.prompts.len(), 1, "asked, --accept-tier t3 or not");
    assert_eq!(writes_sent(&site), 2);
    client.stop().await.unwrap();
    site.stop().await;
}

/// How many AtomicWriteFile requests went to the lab device.
fn file_writes(site: &Site) -> usize {
    let services = site.hub.services_to(&LAB_MAC);
    services.iter().filter(|s| **s == ATOMIC_WRITE_FILE).count()
}

/// The lab device, by instance and address.
pub(super) fn lab() -> Destination {
    Destination {
        address: DeviceAddress::local(&LAB_MAC).unwrap(),
        instance: Some(LAB),
    }
}

/// `file-write` of `input` into File `instance`.
fn into(instance: u32, input: &str) -> FileWrite<'_> {
    FileWrite {
        file_instance: instance,
        start_position: 0,
        input_path: input,
    }
}

/// The refusal in `error`.
pub(super) fn refused(error: Box<dyn std::error::Error>) -> Refusal {
    *error
        .downcast::<Refusal>()
        .unwrap_or_else(|e| panic!("{e}"))
}

/// The events of the audit records in `dir`, with their outcome's result.
pub(super) fn recorded(dir: &Path) -> Vec<(String, String)> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let records = audit(dir);
    let pair = |r: &Value| (text(&r["event"]), text(&r["outcome"]["result"]));
    records.iter().map(pair).collect()
}

/// `file-write` to each File the port names is refused as for a person
/// only, naming `sc-cert stage`, with no AtomicWriteFile sent, recorded on
/// a profile; File 8, which it doesn't name, is written as before, and on
/// a profile recorded as `sending` first and with its outcome after.
#[tokio::test(start_paused = true)]
async fn file_write_sends_nothing_to_a_certificate_file() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("new.txt");
    std::fs::write(&input, b"new").unwrap();
    let input = input.to_str().unwrap();
    let site = sc_site(false, Quirks::default()).await;
    let client = one_shot(&site).await;
    let workspace = workspace(dir.path(), false);
    let desk = open(&workspace, "file-write", "ops".into()).unwrap();
    let json = OutputFormat::Json;
    let to = lab();
    for instance in [5, 6, 7] {
        let bare = boxed(|| unrecorded(&client, &to, into(instance, input), json)).await;
        let mut piped = Typed::new(true, &["100"]);
        let on_profile = (boxed(|| {
            send(
                &client,
                &workspace,
                &desk,
                &to,
                into(instance, input),
                &mut piped,
            )
        }))
        .await;
        for refusal in [refused(bare.unwrap_err()), refused(on_profile.unwrap_err())] {
            assert_eq!(refusal.reason, Reason::PersonOnly);
            assert_eq!(refusal.tier, Some(Tier::T3));
            let message = &refusal.message;
            assert!(message.contains("sc-cert stage"), "{message}");
            assert!(message.contains("names all three"), "{message}");
            assert!(message.contains(CERTIFICATE_FILE), "{message}");
        }
        assert!(piped.prompts.is_empty(), "not asked");
    }
    assert_eq!(file_writes(&site), 0, "nothing sent");
    let refusals = vec![("file-write".to_string(), "refused".to_string()); 3];
    assert_eq!(recorded(dir.path()), refusals);

    boxed(|| unrecorded(&client, &to, into(8, input), json))
        .await
        .unwrap();
    assert_eq!(file_writes(&site), 1);
    let mut piped = Typed::new(false, &[]);
    let done = boxed(|| send(&client, &workspace, &desk, &to, into(8, input), &mut piped));
    let (octets, done) = done.await.unwrap();
    assert_eq!((done.outcome, octets), (Outcome::Ack, 3));
    assert_eq!(file_writes(&site), 2);
    let records = recorded(dir.path());
    let last = [("sending", ""), ("file-write", "ack")].map(|(e, o)| (e.into(), o.into()));
    assert_eq!(records[3..], last);
    client.stop().await.unwrap();
    site.stop().await;
}

/// The device's ports aren't read, as it answers nothing for a while (each
/// read times out): a File no port names may hold a certificate, so it is
/// for a person only. Without a profile, with no audit log to record it,
/// it is refused, naming `--profile`; on a profile off a terminal, refused
/// and recorded; at a terminal it goes only once the device instance is
/// typed, after the reason is shown, recorded as `sending` first, and not
/// sent when that can't be recorded; read again after the prompt and
/// unlearnable still, it goes. No AtomicWriteFile goes before.
#[tokio::test(start_paused = true)]
async fn file_write_where_the_ports_cant_be_read_goes_from_a_person() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("new.txt");
    std::fs::write(&input, b"new").unwrap();
    let input = input.to_str().unwrap();
    let quirks = Quirks {
        swallow_first: REQUESTS * (1 + 1 + DECLINED + 2 * CONFIRMED),
        ..Quirks::default()
    };
    let site = sc_site(false, quirks).await;
    let client = one_shot(&site).await;
    let workspace = workspace(dir.path(), false);
    let desk = open(&workspace, "file-write", "ops".into()).unwrap();
    let json = OutputFormat::Json;
    let to = lab();
    let file = || into(8, input);

    let bare = boxed(|| unrecorded(&client, &to, file(), json)).await;
    let refusal = refused(bare.unwrap_err());
    assert_eq!(
        (refusal.reason, &refusal.missing[..]),
        (Reason::PersonOnly, &["--profile"][..])
    );
    assert!(refusal.message.contains(SILENT), "{}", refusal.message);

    let mut piped = Typed::new(false, &[]);
    let sent = boxed(|| send(&client, &workspace, &desk, &to, file(), &mut piped)).await;
    let refusal = refused(sent.unwrap_err());
    assert_eq!(refusal.reason, Reason::PersonOnly);
    assert!(refusal.message.contains(SILENT), "{}", refusal.message);

    let mut wrong = Typed::new(true, &["99"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &to, file(), &mut wrong)).await;
    assert_eq!(refused(sent.unwrap_err()).reason, Reason::NotConfirmed);
    assert!(wrong.prompts[0].contains(SILENT), "{:?}", wrong.prompts);

    fail_records(|event| event == "sending");
    let mut typed = Typed::new(true, &["100"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &to, file(), &mut typed)).await;
    write_records();
    let error = sent.unwrap_err().to_string();
    assert!(error.contains("could not be recorded first"), "{error}");
    assert_eq!(file_writes(&site), 0, "nothing sent");

    let mut typed = Typed::new(true, &["100"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &to, file(), &mut typed)).await;
    assert_eq!(sent.unwrap().1.outcome, Outcome::Ack);
    assert_eq!(typed.prompts.len(), 1, "asked");
    assert_eq!(file_writes(&site), 1);
    let pairs = [
        ("file-write", "refused"),
        ("declined", ""),
        ("sending", ""),
        ("file-write", "ack"),
    ];
    assert_eq!(
        recorded(dir.path()),
        pairs.map(|(e, o)| (e.into(), o.into()))
    );
    client.stop().await.unwrap();
    site.stop().await;
}

/// Read again once the person confirms: the device, silent at the prompt,
/// now answers that its port names File 5, so nothing is sent, and the
/// refusal names `sc-cert stage` and is recorded.
#[tokio::test(start_paused = true)]
async fn file_write_confirmed_reads_the_ports_again() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("new.txt");
    std::fs::write(&input, b"new").unwrap();
    let input = input.to_str().unwrap();
    // The first read of the ports alone.
    let quirks = Quirks {
        swallow_first: REQUESTS,
        ..Quirks::default()
    };
    let site = sc_site(false, quirks).await;
    let client = one_shot(&site).await;
    let workspace = workspace(dir.path(), false);
    let desk = open(&workspace, "file-write", "ops".into()).unwrap();
    let to = lab();

    let mut typed = Typed::new(true, &["100"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &to, into(5, input), &mut typed)).await;
    let refusal = refused(sent.unwrap_err());
    assert_eq!(refusal.reason, Reason::PersonOnly);
    assert!(
        refusal.message.contains("sc-cert stage"),
        "{}",
        refusal.message
    );
    assert!(typed.prompts[0].contains(SILENT), "{:?}", typed.prompts);
    assert_eq!(file_writes(&site), 0, "nothing sent");
    let refused = vec![("file-write".to_string(), "refused".to_string())];
    assert_eq!(recorded(dir.path()), refused);
    client.stop().await.unwrap();
    site.stop().await;
}

/// Given an address alone, the ports are read again by the instance the
/// person confirmed: this device answers for its Object_List by its own
/// instance only, so its port names File 5 after the prompt alone, and
/// nothing is sent. File 8 goes, its records naming the address and that
/// instance.
#[tokio::test(start_paused = true)]
async fn file_write_reads_the_ports_again_by_the_instance_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("new.txt");
    std::fs::write(&input, b"new").unwrap();
    let input = input.to_str().unwrap();
    let quirks = Quirks {
        refuse_wildcard_list: true,
        ..Quirks::default()
    };
    let site = sc_site(false, quirks).await;
    let client = one_shot(&site).await;
    let workspace = workspace(dir.path(), false);
    let desk = open(&workspace, "file-write", "ops".into()).unwrap();
    let to = Destination {
        instance: None,
        ..lab()
    };

    let mut typed = Typed::new(true, &["100", "100"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &to, into(5, input), &mut typed)).await;
    let refusal = refused(sent.unwrap_err());
    assert_eq!(refusal.reason, Reason::PersonOnly);
    assert!(typed.prompts[0].contains(REFUSED), "{:?}", typed.prompts);
    assert_eq!(file_writes(&site), 0, "nothing sent");

    let sent = boxed(|| send(&client, &workspace, &desk, &to, into(8, input), &mut typed)).await;
    assert_eq!(sent.unwrap().1.outcome, Outcome::Ack);
    assert_eq!(file_writes(&site), 1);
    let records = audit(dir.path());
    assert_eq!(records.len(), 3, "{records:?}");
    for record in records {
        assert_eq!(record["address"], "10.0.0.100:47808", "{record}");
        assert_eq!(record["device"], LAB, "{record}");
    }
    client.stop().await.unwrap();
    site.stop().await;
}

/// A client whose discovery table has the lab device, at its address, as
/// device 4242, which it isn't: any node's I-Am can say so. With it the
/// destination it resolves for the station named by network and MAC, taken
/// from that row with nothing asked of the device.
pub(super) async fn misnamed(site: &Site) -> (BACnetClient<TestTransport>, Destination) {
    let port = hub_port(&site.hub, [10, 0, 0, 3], Quirks::default());
    // The target names the client's own network, so the site can answer.
    let options = ClientOptions::default().with_network_number(NetworkNumberSource::Given(7));
    let started = BACnetClient::start_with_options(ClientConfig::default(), port, options).await;
    let client = started.unwrap();
    client.add_device(4242, &LAB_MAC).await.unwrap();
    let mac: String = LAB_MAC.iter().map(|b| format!("{b:02X}")).collect();
    let before = site.hub.services_to(&LAB_MAC).len();
    let to = resolve(&client, &format!("7:0x{mac}"), Duration::from_secs(1)).await;
    let to = to.unwrap();
    assert_eq!(to.instance, Some(4242), "the row's");
    assert_eq!(site.hub.services_to(&LAB_MAC).len(), before, "not asked");
    (client, to)
}

/// The error for a device taken for 4242 that says it is 100, which names
/// both instances and the `target` that reaches it.
pub(super) fn is_another_device(error: &str, target: &str) {
    assert!(error.contains("answers as device 100,"), "{error}");
    assert!(error.contains("not as device 4242,"), "{error}");
    assert!(error.contains("nothing was sent"), "{error}");
    assert!(error.ends_with(&format!("name it as {target}")), "{error}");
}

/// A discovery table that names the device wrongly doesn't get a File its
/// port names written: read by that instance the ports can't be learned,
/// so the device is asked which it is, and as it answers with another
/// nothing is asked of the person or sent. It is recorded.
#[tokio::test(start_paused = true)]
async fn file_write_to_a_device_the_table_misnames_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("new.txt");
    std::fs::write(&input, b"new").unwrap();
    let input = input.to_str().unwrap();
    let site = sc_site(false, Quirks::default()).await;
    let (client, to) = misnamed(&site).await;
    let workspace = workspace(dir.path(), false);
    let desk = open(&workspace, "file-write", "ops".into()).unwrap();

    let mut typed = Typed::new(true, &["4242"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &to, into(5, input), &mut typed)).await;
    is_another_device(&sent.unwrap_err().to_string(), "100");
    assert!(typed.prompts.is_empty(), "not asked");
    assert_eq!(file_writes(&site), 0, "nothing sent");
    let not_sent = vec![("file-write".to_string(), "not-sent".to_string())];
    assert_eq!(recorded(dir.path()), not_sent);
    client.stop().await.unwrap();
    site.stop().await;
}

/// Given an address alone, at a terminal, the device's instance is read
/// before the prompt; when that read fails too, nothing is sent and the
/// audit log records it as not sent, as each refusal on a profile is.
#[tokio::test(start_paused = true)]
async fn file_write_whose_device_cant_be_named_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("new.txt");
    std::fs::write(&input, b"new").unwrap();
    let input = input.to_str().unwrap();
    let quirks = Quirks {
        silent: true,
        ..Quirks::default()
    };
    let site = sc_site(false, quirks).await;
    let client = one_shot(&site).await;
    let workspace = workspace(dir.path(), false);
    let desk = open(&workspace, "file-write", "ops".into()).unwrap();
    let to = Destination {
        instance: None,
        ..lab()
    };

    let mut typed = Typed::new(true, &["100"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &to, into(8, input), &mut typed)).await;
    let error = sent.unwrap_err().to_string();
    assert!(error.contains("reading which device answers"), "{error}");
    assert!(typed.prompts.is_empty(), "not asked");
    assert_eq!(file_writes(&site), 0, "nothing sent");
    let not_sent = vec![("file-write".to_string(), "not-sent".to_string())];
    assert_eq!(recorded(dir.path()), not_sent);
    client.stop().await.unwrap();
    site.stop().await;
}
