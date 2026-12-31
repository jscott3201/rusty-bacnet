//! `delete-object` of a File a BACnet/SC port of the device may keep a
//! certificate in (#3130), on the in-memory site, the device at revision 24
//! with its port naming Files 5 to 7: one the port names is refused, a
//! person at a terminal or not; File 8, which it doesn't, goes as before;
//! on a device whose ports can't be read a File goes only for a person on a
//! profile, recorded first. An object that isn't a File goes with nothing
//! read. The wire is watched for DeleteObject throughout. On paused time.

use std::cell::Cell;
use std::net::Ipv4Addr;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_client::client::{BACnetClient, ClientConfig};
use bacnet_tool::safety::Outcome;
use bacnet_tool::safety::audit::testing::{fail_records, write_records};
use bacnet_tool::safety::certs::{REFUSED, SILENT};
use bacnet_tool::safety::desk::Desk;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::MacAddr;
use bacnet_types::enums::ObjectType;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use clap::{CommandFactory, FromArgMatches};
use tokio::sync::mpsc;

use super::cli_cert_files::{
    CONFIRMED, DECLINED, REQUESTS, is_another_device, lab, misnamed, recorded, refused,
};
use super::cli_sc_cert::sc_site;
use super::cli_writes::{self, av1, one_shot, workspace};
use super::site::{OwnId, Quirks, Site};
use super::writes::{LAB, LAB_MAC, audit};
use crate::args::Cli;
use crate::commands::device::delete_unrecorded;
use crate::commands::write::WriteProfile;
use crate::commands::write::delete_object::send;
use crate::commands::write::desk::open;
use crate::commands::write::profile::Workspace;
use crate::core::guard::tier_tests::Typed;
use crate::core::guard::{Reason, Refusal};
use crate::destination::{Destination, resolve};
use crate::heap::boxed;
use crate::output::OutputFormat;
use crate::transport::TransportArgs;

/// DeleteObject's service choice.
const DELETE_OBJECT: u8 = 11;

type Sent = Result<Outcome, Box<dyn std::error::Error>>;

/// File `instance`.
fn file(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::FILE, instance).unwrap()
}

/// How many DeleteObject requests went to the lab device.
fn deletions(site: &Site) -> usize {
    let services = site.hub.services_to(&LAB_MAC);
    services.iter().filter(|s| **s == DELETE_OBJECT).count()
}

/// Audit records' events and results, as `recorded` gives them.
fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    let pair = |(event, result): &(&str, &str)| (event.to_string(), result.to_string());
    expected.iter().map(pair).collect()
}

/// A one-shot client on a site, and profile `lab`'s desk.
struct Lab {
    dir: tempfile::TempDir,
    site: Site,
    client: BACnetClient<TestTransport>,
    workspace: Workspace,
    desk: Desk,
}

impl Lab {
    /// On the device whose port names Files 5 to 7, behaving as `quirks`
    /// say.
    async fn new(quirks: Quirks) -> Self {
        Self::on(sc_site(false, quirks).await).await
    }

    /// On `site`.
    async fn on(site: Site) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let client = one_shot(&site).await;
        let workspace = workspace(dir.path(), false);
        let desk = open(&workspace, "delete-object", "ops".into()).unwrap();
        Self {
            dir,
            site,
            client,
            workspace,
            desk,
        }
    }

    /// On the same device, whose client takes it for device 4242, as the
    /// destination does.
    async fn misnamed(quirks: Quirks) -> (Self, Destination) {
        let mut lab = Self::new(quirks).await;
        let (client, to) = misnamed(&lab.site).await;
        let before = std::mem::replace(&mut lab.client, client);
        before.stop().await.unwrap();
        (lab, to)
    }

    /// `delete-object` of `object` on the profile, answered by `typed`.
    async fn on_profile(&self, object: ObjectIdentifier, typed: &mut Typed) -> Sent {
        self.on_profile_to(&lab(), object, typed).await
    }

    /// [`on_profile`](Self::on_profile), at `to`.
    async fn on_profile_to(
        &self,
        to: &Destination,
        object: ObjectIdentifier,
        typed: &mut Typed,
    ) -> Sent {
        let (client, workspace, desk) = (&self.client, &self.workspace, &self.desk);
        let done = boxed(|| send(client, workspace, desk, to, object, typed)).await?;
        assert_eq!(done.audit, None, "its outcome is recorded");
        Ok(done.outcome)
    }

    /// `delete-object` of `object` without a profile.
    async fn bare(&self, object: ObjectIdentifier) -> Result<(), Box<dyn std::error::Error>> {
        let (client, to) = (&self.client, lab());
        boxed(|| delete_unrecorded(client, &to, object, OutputFormat::Json)).await
    }

    async fn stop(self) {
        self.client.stop().await.unwrap();
        self.site.stop().await;
    }
}

/// The refusal of a deletion of a File the port names.
fn is_named(refusal: &Refusal) {
    assert_eq!(refusal.reason, Reason::PersonOnly);
    assert!(refusal.missing.is_empty(), "no flag lets it go");
    let message = &refusal.message;
    assert!(
        message.contains("while a BACnet/SC port of this device names it"),
        "{message}"
    );
    assert!(message.contains("`bacnet sc-cert stage`"), "{message}");
    assert!(message.contains("names all three"), "{message}");
    assert!(message.ends_with("; nothing was sent"), "{message}");
}

/// Each File the port names is refused, saying so, without a profile, on
/// one at a terminal and on one off it, with nothing asked and no
/// DeleteObject sent, recorded on a profile; also when that record can't be
/// written, which the refusal then says.
#[tokio::test(start_paused = true)]
async fn a_file_the_port_names_is_never_deleted() {
    let lab = Lab::new(Quirks::default()).await;
    let mut typed = Typed::new(true, &["100"; 4]);
    let mut piped = Typed::new(false, &[]);
    for instance in [5, 6, 7] {
        is_named(&refused(lab.bare(file(instance)).await.unwrap_err()));
        for confirm in [&mut typed, &mut piped] {
            let sent = lab.on_profile(file(instance), confirm).await;
            is_named(&refused(sent.unwrap_err()));
        }
    }
    let refusals = pairs(&[("delete-object", "refused"); 6]);
    assert_eq!(recorded(lab.dir.path()), refusals);
    let first = &audit(lab.dir.path())[0];
    assert_eq!(first["object"], "file 5", "{first}");
    assert_eq!(first["device"], LAB, "{first}");

    fail_records(|_| true);
    let sent = lab.on_profile(file(5), &mut typed).await;
    write_records();
    let refusal = refused(sent.unwrap_err());
    is_named(&refusal);
    assert!(refusal.audit.is_some(), "it says it wasn't recorded");
    assert!(typed.prompts.is_empty(), "not asked");
    assert_eq!(deletions(&lab.site), 0, "nothing sent");
    lab.stop().await;
}

/// File 8, which the port doesn't name, goes as before without a profile,
/// asking nothing.
#[tokio::test(start_paused = true)]
async fn a_file_no_port_names_is_deleted() {
    let lab = Lab::new(Quirks::default()).await;
    lab.bare(file(8)).await.unwrap();
    assert_eq!(deletions(&lab.site), 1);
    lab.stop().await;
}

/// The same on a profile, off a terminal: recorded as `sending` before any
/// DeleteObject is on the wire, and with its outcome after; not sent when
/// the first record can't be written.
#[tokio::test(start_paused = true)]
async fn a_deletion_on_a_profile_is_recorded_first() {
    let lab = Lab::new(Quirks::default()).await;
    let mut piped = Typed::new(false, &[]);
    fail_records(|event| event == "sending");
    let error = lab.on_profile(file(8), &mut piped).await.unwrap_err();
    write_records();
    let error = error.to_string();
    assert!(error.contains("could not be recorded first"), "{error}");
    assert_eq!(deletions(&lab.site), 0, "nothing sent");

    // Looks at the wire as each record is written, and fails none.
    let (hub, seen) = (Arc::clone(&lab.site.hub), Rc::new(Cell::new(None)));
    let at_first = Rc::clone(&seen);
    fail_records(move |event| {
        if event == "sending" {
            at_first.set(Some(hub.services_to(&LAB_MAC).contains(&DELETE_OBJECT)));
        }
        false
    });
    let sent = lab.on_profile(file(8), &mut piped).await;
    write_records();
    assert_eq!(sent.unwrap(), Outcome::Ack);
    assert_eq!(seen.get(), Some(false), "recorded before it was sent");
    assert_eq!(deletions(&lab.site), 1);
    let expected = pairs(&[("sending", ""), ("delete-object", "ack")]);
    assert_eq!(recorded(lab.dir.path()), expected);
    lab.stop().await;
}

/// The device's ports can't be read, as it answers nothing for a while: any
/// File may hold a certificate. Without a profile it is refused, naming
/// `--profile`; on one off a terminal, refused; at a terminal it goes only
/// once the device instance is typed, after the reason is shown, recorded
/// first, and not sent when that can't be. No DeleteObject goes before.
#[tokio::test(start_paused = true)]
async fn where_the_ports_cant_be_read_a_file_goes_from_a_person() {
    let quirks = Quirks {
        swallow_first: REQUESTS * (1 + 1 + 2 * DECLINED + 2 * CONFIRMED),
        ..Quirks::default()
    };
    let lab = Lab::new(quirks).await;

    let refusal = refused(lab.bare(file(8)).await.unwrap_err());
    assert_eq!(refusal.reason, Reason::PersonOnly);
    assert_eq!(refusal.missing, ["--profile"]);
    assert!(refusal.message.contains(SILENT), "{}", refusal.message);

    let mut piped = Typed::new(false, &["100"]);
    let refusal = refused(lab.on_profile(file(8), &mut piped).await.unwrap_err());
    assert_eq!(refusal.reason, Reason::PersonOnly);
    assert!(refusal.message.contains(SILENT), "{}", refusal.message);
    assert!(piped.prompts.is_empty(), "a pipe is not asked");

    // The wrong instance, then the end of input.
    for answers in [&["99"][..], &[]] {
        let mut typed = Typed::new(true, answers);
        let refusal = refused(lab.on_profile(file(8), &mut typed).await.unwrap_err());
        assert_eq!(refusal.reason, Reason::NotConfirmed);
        let prompt = &typed.prompts[0];
        assert!(prompt.contains("delete file 8, device 100"), "{prompt}");
        assert!(prompt.contains(SILENT), "{prompt}");
        assert!(prompt.contains("the device instance (100)"), "{prompt}");
    }

    fail_records(|event| event == "sending");
    let mut typed = Typed::new(true, &["100"]);
    let error = lab.on_profile(file(8), &mut typed).await.unwrap_err();
    write_records();
    let error = error.to_string();
    assert!(error.contains("could not be recorded first"), "{error}");
    assert_eq!(deletions(&lab.site), 0, "nothing sent");

    let mut typed = Typed::new(true, &["100"]);
    let sent = lab.on_profile(file(8), &mut typed).await;
    assert_eq!(sent.unwrap(), Outcome::Ack);
    assert_eq!(typed.prompts.len(), 1, "asked");
    assert_eq!(deletions(&lab.site), 1);
    let expected = pairs(&[
        ("delete-object", "refused"),
        ("declined", ""),
        ("declined", ""),
        ("sending", ""),
        ("delete-object", "ack"),
    ]);
    assert_eq!(recorded(lab.dir.path()), expected);
    lab.stop().await;
}

/// Read again once the person confirms: the device, silent at the prompt,
/// now answers that its port names File 5, so nothing is sent.
#[tokio::test(start_paused = true)]
async fn a_confirmed_deletion_reads_the_ports_again() {
    // The first read of the ports alone.
    let quirks = Quirks {
        swallow_first: REQUESTS,
        ..Quirks::default()
    };
    let lab = Lab::new(quirks).await;
    let mut typed = Typed::new(true, &["100"]);
    let sent = lab.on_profile(file(5), &mut typed).await;
    is_named(&refused(sent.unwrap_err()));
    assert!(typed.prompts[0].contains(SILENT), "{:?}", typed.prompts);
    assert_eq!(deletions(&lab.site), 0, "nothing sent");
    let expected = pairs(&[("delete-object", "refused")]);
    assert_eq!(recorded(lab.dir.path()), expected);
    lab.stop().await;
}

/// A discovery table that names the device wrongly doesn't get a File its
/// port names deleted: read by that instance the ports can't be learned,
/// so the device is asked which it is, and as it answers with another
/// nothing is asked of the person or sent. It is recorded.
#[tokio::test(start_paused = true)]
async fn a_device_the_table_misnames_loses_no_file() {
    let (lab, to) = Lab::misnamed(Quirks::default()).await;
    let mut typed = Typed::new(true, &["4242"]);
    let sent = lab.on_profile_to(&to, file(5), &mut typed).await;
    is_another_device(&sent.unwrap_err().to_string(), "100");
    assert!(typed.prompts.is_empty(), "not asked");
    assert_eq!(deletions(&lab.site), 0, "nothing sent");
    let expected = pairs(&[("delete-object", "not-sent")]);
    assert_eq!(recorded(lab.dir.path()), expected);
    lab.stop().await;
}

/// The ways a device refuses to say which it is by the wildcard instance.
const REFUSALS: [OwnId; 3] = [OwnId::Refused, OwnId::OtherObject, OwnId::WildcardAck];

/// The same table, and a device that refuses to say which it is by the
/// wildcard instance: it is asked for Device 4242, which it doesn't have,
/// so nothing is asked of the person or sent.
#[tokio::test(start_paused = true)]
async fn a_misnamed_device_that_refuses_the_wildcard_loses_no_file() {
    for refusal in REFUSALS {
        let quirks = Quirks {
            own_id: Some(refusal),
            ..Quirks::default()
        };
        let (lab, to) = Lab::misnamed(quirks).await;
        let mut typed = Typed::new(true, &["4242"]);
        let sent = lab.on_profile_to(&to, file(5), &mut typed).await;
        let error = sent.unwrap_err().to_string();
        assert!(
            error.contains("has no Device object 4242,"),
            "{refusal:?}: {error}"
        );
        assert!(typed.prompts.is_empty(), "{refusal:?}: not asked");
        assert_eq!(deletions(&lab.site), 0, "{refusal:?}: nothing sent");
        let expected = pairs(&[("delete-object", "not-sent")]);
        assert_eq!(recorded(lab.dir.path()), expected, "{refusal:?}");
        lab.stop().await;
    }
}

/// Named rightly, a device that refuses the wildcard is asked for that
/// Device object, one read more, and the deletion goes on. One that refuses
/// that too hasn't said, so nothing is sent.
#[tokio::test(start_paused = true)]
async fn a_device_that_refuses_the_wildcard_is_asked_for_the_one_given() {
    let mut requests = Vec::new();
    let named = [None].into_iter().chain(REFUSALS.map(Some));
    for own_id in named {
        let quirks = Quirks {
            swallow_first: REQUESTS,
            own_id,
            ..Quirks::default()
        };
        let lab = Lab::new(quirks).await;
        let mut typed = Typed::new(true, &["100"]);
        let sent = lab.on_profile(file(8), &mut typed).await;
        assert_eq!(sent.unwrap(), Outcome::Ack, "{own_id:?}");
        assert_eq!(deletions(&lab.site), 1, "{own_id:?}");
        requests.push(lab.site.hub.services_to(&LAB_MAC).len());
        lab.stop().await;
    }
    let one_more = requests[0] + 1;
    assert_eq!(requests[1..], [one_more; 3], "one read more");

    let quirks = Quirks {
        swallow_first: REQUESTS,
        own_id: Some(OwnId::Denied),
        ..Quirks::default()
    };
    let lab = Lab::new(quirks).await;
    let mut typed = Typed::new(true, &["100"]);
    let sent = lab.on_profile(file(8), &mut typed).await;
    let error = sent.unwrap_err().to_string();
    assert!(
        error.contains("didn't say whether it is device 100,"),
        "{error}"
    );
    assert!(typed.prompts.is_empty(), "not asked");
    assert_eq!(deletions(&lab.site), 0, "nothing sent");
    lab.stop().await;
}

/// The router at 10.0.0.9 to network 2, whose station 5 is device 100. Its
/// I-Am, or one sent for it, says 4242, and it refuses every other request.
/// `asked` takes the confirmed services sent to it. With `cut`, the link
/// fails to send the question which device it is.
fn routed_station(asked: Arc<Mutex<Vec<u8>>>, cut: bool) -> TestTransport {
    let (inbox, inbound) = mpsc::channel(32);
    TestTransport::builder()
        .local_mac(&[10, 0, 0, 1, 0xBA, 0xC0])
        .inbound(inbound)
        .on_send(move |frame| {
            let npdu = frame.decode_npdu();
            // Object_Identifier (75) of the wildcard Device.
            let wildcard = [0x0C, 0x02, 0x3F, 0xFF, 0xFF, 0x19, 75];
            let mut sent = Ok(());
            let apdu = match npdu.payload[..] {
                [0x10, 8, ..] => {
                    let device = [0x10, 0, 0xC4, 0x02, 0x00, 0x10, 0x92];
                    [&device[..], &[0x22, 0x01, 0xE0, 0x91, 3, 0x21, 15]].concat()
                }
                [0x00..=0x0F, _, id, service, ref data @ ..] => {
                    asked.lock().unwrap().push(service);
                    if cut && *data == wildcard {
                        sent = Err(Error::Transport(std::io::Error::other("cut")));
                        Vec::new()
                    } else if *data == wildcard {
                        let object = [0x30, id, service, 0x0C, 2, 0, 0, 100, 0x19, 75];
                        [&object[..], &[0x3E, 0xC4, 2, 0, 0, 100, 0x3F]].concat()
                    } else {
                        vec![0x50, id, service, 0x91, 1, 0x91, 31]
                    }
                }
                _ => Vec::new(),
            };
            if !apdu.is_empty() {
                // From network 2, station 5.
                let back = [&[0x01, 0x08, 0, 2, 1, 5][..], &apdu].concat();
                let router = MacAddr::from_slice(&[10, 0, 0, 9, 0xBA, 0xC0]);
                let back = ReceivedNpdu::unverified(back.into(), router, false, Vec::new(), None);
                inbox.try_send(back).unwrap();
            }
            async { sent }
        })
        .build()
}

/// The error for a deletion of File 5 at [`routed_station`], with nothing
/// asked of the person and no DeleteObject sent, recorded with that error.
async fn not_deleted_at_a_routed_station(cut: bool) -> String {
    let mut lab = Lab::new(Quirks::default()).await;
    let asked = Arc::new(Mutex::new(Vec::new()));
    let port = routed_station(Arc::clone(&asked), cut);
    let client = BACnetClient::start(ClientConfig::default(), port).await;
    let before = std::mem::replace(&mut lab.client, client.unwrap());
    before.stop().await.unwrap();
    let to = resolve(&lab.client, "2:0x05", Duration::from_secs(1)).await;
    let to = to.unwrap();
    assert_eq!((to.address.network(), to.instance), (2, Some(4242)));

    let mut typed = Typed::new(true, &["4242"]);
    let sent = lab.on_profile_to(&to, file(5), &mut typed).await;
    let error = sent.unwrap_err().to_string();
    assert!(typed.prompts.is_empty(), "not asked");
    let asked = asked.lock().unwrap().clone();
    assert!(!asked.is_empty() && !asked.contains(&DELETE_OBJECT));
    let records = audit(lab.dir.path());
    assert_eq!(records.len(), 1, "{records:?}");
    let outcome = &records[0]["outcome"];
    assert_eq!(outcome["result"], "not-sent");
    let why = outcome["why"].as_str().unwrap();
    assert_eq!(error, format!("delete-object: {why}"));
    lab.stop().await;
    error
}

/// Behind a router the error names the device by its network too: a bare
/// instance is looked for on this network alone.
#[tokio::test(start_paused = true)]
async fn a_routed_device_the_table_misnames_is_named_with_its_network() {
    is_another_device(&not_deleted_at_a_routed_station(false).await, "2:100");
}

/// A question the link fails to send says nothing of the device: nothing is
/// sent, and the error blames the way there, not the device.
#[tokio::test(start_paused = true)]
async fn a_question_that_fails_on_the_way_sends_nothing() {
    let error = not_deleted_at_a_routed_station(true).await;
    assert!(
        error.contains("failed on the way (this client, its link or a router); nothing was sent"),
        "{error}"
    );
    assert!(!error.contains("didn't say"), "{error}");
}

/// A device that is silent when asked which it is keeps the instance it was
/// given: the person is asked for that one, and the ports, read again,
/// decide.
#[tokio::test(start_paused = true)]
async fn a_device_silent_when_asked_keeps_the_instance_given() {
    for (instance, goes) in [(5, false), (8, true)] {
        // The first read of the ports and the question.
        let quirks = Quirks {
            swallow_first: REQUESTS * DECLINED,
            ..Quirks::default()
        };
        let lab = Lab::new(quirks).await;
        let mut typed = Typed::new(true, &["100"]);
        let sent = lab.on_profile(file(instance), &mut typed).await;
        let prompt = &typed.prompts[0];
        assert!(prompt.contains("the device instance (100)"), "{prompt}");
        match goes {
            true => assert_eq!(sent.unwrap(), Outcome::Ack),
            false => is_named(&refused(sent.unwrap_err())),
        }
        assert_eq!(deletions(&lab.site), usize::from(goes));
        lab.stop().await;
    }
}

/// Given an address alone, the ports are read again by the instance the
/// person confirmed: this device answers for its Object_List by its own
/// instance only, so its port names File 5 after the prompt alone, and
/// nothing is sent. File 8 goes. Every record names the address and that
/// instance, one not confirmed too.
#[tokio::test(start_paused = true)]
async fn the_ports_are_read_again_by_the_instance_confirmed() {
    let quirks = Quirks {
        refuse_wildcard_list: true,
        ..Quirks::default()
    };
    let site = Lab::new(quirks).await;
    let to = Destination {
        instance: None,
        ..lab()
    };
    let mut typed = Typed::new(true, &["100", "99", "100"]);
    let sent = site.on_profile_to(&to, file(5), &mut typed).await;
    is_named(&refused(sent.unwrap_err()));
    assert!(typed.prompts[0].contains(REFUSED), "{:?}", typed.prompts);
    let sent = site.on_profile_to(&to, file(8), &mut typed).await;
    assert_eq!(refused(sent.unwrap_err()).reason, Reason::NotConfirmed);
    assert_eq!(deletions(&site.site), 0, "nothing sent");

    let sent = site.on_profile_to(&to, file(8), &mut typed).await;
    assert_eq!(sent.unwrap(), Outcome::Ack);
    assert_eq!(deletions(&site.site), 1);
    let expected = pairs(&[
        ("delete-object", "refused"),
        ("declined", ""),
        ("sending", ""),
        ("delete-object", "ack"),
    ]);
    assert_eq!(recorded(site.dir.path()), expected);
    for record in audit(site.dir.path()) {
        assert_eq!(record["address"], "10.0.0.100:47808", "{record}");
        assert_eq!(record["device"], LAB, "{record}");
    }
    site.stop().await;
}

/// Given an address alone, off a terminal, for a File no port names: the
/// instance isn't read, and the records name the address.
#[tokio::test(start_paused = true)]
async fn a_deletion_by_address_records_the_address() {
    let site = Lab::new(Quirks::default()).await;
    let to = Destination {
        instance: None,
        ..lab()
    };
    let mut piped = Typed::new(false, &[]);
    let sent = site.on_profile_to(&to, file(8), &mut piped).await;
    assert_eq!(sent.unwrap(), Outcome::Ack);
    let records = audit(site.dir.path());
    assert_eq!(records.len(), 2, "{records:?}");
    for record in records {
        assert_eq!(record["address"], "10.0.0.100:47808", "{record}");
    }
    site.stop().await;
}

/// Given an address alone, at a terminal, the device's instance is read
/// before the prompt; when that fails too nothing is asked or sent, and the
/// audit log says it was not sent.
#[tokio::test(start_paused = true)]
async fn a_device_that_cant_be_named_keeps_its_file() {
    let quirks = Quirks {
        silent: true,
        ..Quirks::default()
    };
    let site = Lab::new(quirks).await;
    let to = Destination {
        instance: None,
        ..lab()
    };
    let mut typed = Typed::new(true, &["100"]);
    let sent = site.on_profile_to(&to, file(8), &mut typed).await;
    let error = sent.unwrap_err().to_string();
    assert!(error.contains("reading which device answers"), "{error}");
    assert!(typed.prompts.is_empty(), "not asked");
    assert_eq!(deletions(&site.site), 0, "nothing sent");
    let expected = pairs(&[("delete-object", "not-sent")]);
    assert_eq!(recorded(site.dir.path()), expected);
    site.stop().await;
}

/// On a device with no BACnet/SC port a File's DeleteObject goes as before,
/// once the device has been read: this device has no File 8, and says so.
#[tokio::test(start_paused = true)]
async fn on_a_device_with_no_sc_port_a_file_goes_as_before() {
    let lab = Lab::on(cli_writes::site().await).await;
    let error = lab.bare(file(8)).await.unwrap_err();
    assert!(error.to_string().contains("unknown-object"), "{error}");
    assert_eq!(deletions(&lab.site), 1);
    let services = lab.site.hub.services_to(&LAB_MAC);
    assert_eq!(services.last(), Some(&DELETE_OBJECT), "{services:?}");
    assert!(services.len() > 1, "its ports were read: {services:?}");
    lab.stop().await;
}

/// An object that isn't a File goes with nothing read, on a profile or
/// not: DeleteObject is the only request. One the device refuses is
/// recorded so.
#[tokio::test(start_paused = true)]
async fn an_object_that_isnt_a_file_is_deleted_with_nothing_read() {
    let lab = Lab::on(cli_writes::site().await).await;
    lab.bare(av1()).await.unwrap();
    assert_eq!(lab.site.hub.services_to(&LAB_MAC), [DELETE_OBJECT]);

    let mut piped = Typed::new(false, &[]);
    let device = ObjectIdentifier::new(ObjectType::DEVICE, LAB).unwrap();
    let sent = lab.on_profile(device, &mut piped).await.unwrap();
    assert!(matches!(sent, Outcome::Refused(_)), "{sent:?}");
    assert_eq!(lab.site.hub.services_to(&LAB_MAC), [DELETE_OBJECT; 2]);
    let expected = pairs(&[("sending", ""), ("delete-object", "error")]);
    assert_eq!(recorded(lab.dir.path()), expected);
    lab.stop().await;
}

/// The command line `args`, parsed as `main` parses it.
fn parsed(args: &'static [&'static str]) -> Cli {
    crate::parse_on_large_stack(move || {
        let mut matches = Cli::command().try_get_matches_from(args).unwrap();
        Cli::from_arg_matches_mut(&mut matches).unwrap()
    })
}

/// The command `args`, through the one-shot dispatch, on `lab`'s profile.
/// The lab's site is stopped after, and its folder kept for the caller.
async fn dispatched(
    lab: Lab,
    args: &'static [&'static str],
) -> (Result<(), String>, usize, tempfile::TempDir) {
    let mut cli = parsed(args);
    let transport =
        TransportArgs::from_cli(&cli, Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST).unwrap();
    cli.write_profile = Some(Box::new(WriteProfile {
        workspace: lab.workspace,
        args: transport,
        desk: Mutex::new(Some(lab.desk)),
    }));
    let client = Arc::new(lab.client);
    let ran = boxed(|| crate::execute_command(&client, &cli, OutputFormat::Json)).await;
    let ran = ran.map_err(|error| error.to_string());
    let sent = deletions(&lab.site);
    client.stop().await.unwrap();
    lab.site.stop().await;
    (ran, sent, lab.dir)
}

/// The command itself, through the one-shot dispatch: `delete-object` of a
/// File the port names is refused.
#[tokio::test(start_paused = true)]
async fn the_command_judges_the_file() {
    let Lab { site, client, .. } = Lab::new(Quirks::default()).await;
    let client = Arc::new(client);
    let named = parsed(&["bacnet", "delete-object", "10.0.0.100:47808", "file:5"]);
    let ran = boxed(|| crate::execute_command(&client, &named, OutputFormat::Json)).await;
    is_named(&refused(ran.unwrap_err()));
    assert_eq!(deletions(&site), 0, "nothing sent");
    client.stop().await.unwrap();
    site.stop().await;
}

/// With a profile loaded the command goes through its audit log, and a
/// deletion the device refuses is the command's error, never a success.
#[tokio::test(start_paused = true)]
async fn the_command_uses_its_profile() {
    let file = &[
        "bacnet",
        "delete-object",
        "10.0.0.100:47808",
        "file:8",
        "--profile",
        "lab",
    ];
    let (ran, sent, dir) = dispatched(Lab::new(Quirks::default()).await, file).await;
    assert_eq!((ran, sent), (Ok(()), 1));
    let expected = pairs(&[("sending", ""), ("delete-object", "ack")]);
    assert_eq!(recorded(dir.path()), expected);

    let device = &[
        "bacnet",
        "delete-object",
        "10.0.0.100:47808",
        "device:100",
        "--profile",
        "lab",
    ];
    let (ran, sent, dir) = dispatched(Lab::new(Quirks::default()).await, device).await;
    let error = ran.unwrap_err();
    assert!(error.starts_with("delete-object: error "), "{error}");
    assert_eq!(sent, 1);
    let expected = pairs(&[("sending", ""), ("delete-object", "error")]);
    assert_eq!(recorded(dir.path()), expected);
}
