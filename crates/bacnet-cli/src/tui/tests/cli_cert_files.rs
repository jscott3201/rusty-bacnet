//! A File a BACnet/SC port of the device keeps a certificate in is for a
//! person only from the one-shot CLI too (#3117), on the in-memory site,
//! the device at revision 24 with its port naming Files 5 to 7: `write` of
//! File_Size to one goes at a terminal alone, once the instance is typed,
//! never on `--accept-tier`, and to File 8, which the port doesn't name,
//! it is T3 as before. `file-write` sends nothing to one, naming `sc-cert
//! stage`, and writes File 8. On paused time.

use bacnet_ops::DeviceAddress;
use bacnet_tool::safety::Tier;
use bacnet_tool::safety::certs::CERTIFICATE_FILE;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;

use super::cli_sc_cert::sc_site;
use super::cli_writes::{one_shot, refusal, request, wrote};
use super::site::{Quirks, Site};
use super::writes::{LAB, LAB_MAC, writes_sent};
use crate::commands::file::file_write_cmd;
use crate::commands::write::desk::Asked;
use crate::core::guard::tier_tests::Typed;
use crate::core::guard::{Reason, Refusal};
use crate::destination::Destination;
use crate::heap::boxed;
use crate::output::OutputFormat;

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

/// How many AtomicWriteFile requests reached the lab device.
fn file_writes(site: &Site) -> usize {
    let services = site.hub.services_to(&LAB_MAC);
    services.iter().filter(|s| **s == ATOMIC_WRITE_FILE).count()
}

/// `file-write` to each File the port names is refused as for a person
/// only, naming `sc-cert stage`, with no AtomicWriteFile sent; File 8 it
/// writes.
#[tokio::test(start_paused = true)]
async fn file_write_sends_nothing_to_a_certificate_file() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("new.txt");
    std::fs::write(&input, b"new").unwrap();
    let input = input.to_str().unwrap();
    let site = sc_site(false, Quirks::default()).await;
    let client = one_shot(&site).await;
    let to = Destination {
        address: DeviceAddress::local(&LAB_MAC).unwrap(),
        instance: Some(LAB),
    };
    let json = OutputFormat::Json;
    for instance in [5, 6, 7] {
        let sent = boxed(|| file_write_cmd(&client, &to, instance, 0, input, json)).await;
        let refused = sent.unwrap_err().downcast::<Refusal>().unwrap();
        assert_eq!(refused.reason, Reason::PersonOnly);
        assert_eq!(refused.tier, Some(Tier::T3));
        let message = &refused.message;
        assert!(message.contains("sc-cert stage"), "{message}");
        assert!(message.contains(CERTIFICATE_FILE), "{message}");
    }
    assert_eq!(file_writes(&site), 0, "nothing sent");
    boxed(|| file_write_cmd(&client, &to, 8, 0, input, json))
        .await
        .unwrap();
    assert_eq!(file_writes(&site), 1);
    client.stop().await.unwrap();
    site.stop().await;
}
