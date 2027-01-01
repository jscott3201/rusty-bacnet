//! `sc-cert` (#2852) on the in-memory site. Against the lab device, which
//! has no BACnet/SC port: a step for a person only is refused off a
//! terminal before the device is looked for, and a port that isn't a
//! BACnet/SC one is read and the step recorded as not sent, with nothing
//! asked. Against a device at revision 24 whose Network Port 2 is a
//! BACnet/SC port: an activation not confirmed is recorded as declined;
//! one with nothing pending is recorded as not sent, with no
//! ReinitializeDevice and no password sent; one confirmed by the typed
//! instance with changes pending is recorded as `sending` before it goes,
//! then with its outcome, its password in neither record. On paused time.

use std::borrow::Cow;
use std::io::BufRead;
use std::sync::Arc;

use bacnet_objects::color::ColorTemperatureObject;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::device_identity::build_database_with_extra;
use bacnet_objects::file::FileObject;
use bacnet_objects::property_metadata::{
    PropertyConformance, PropertyMetadata, PropertyWriteCapability,
};
use bacnet_objects::traits::BACnetObject;
use bacnet_tool::safety::Outcome;
use bacnet_types::enums::{
    ErrorClass, ErrorCode, NetworkType, ObjectType, PropertyIdentifier as P,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::protocol_revision::ProtocolRevision;
use serde_json::{Value, json};

use super::cli_writes::{one_shot, site, workspace};
use super::lab::lab_identity;
use super::site::{ClientLimits, Quirks, Server, Site};
use super::writes::{LAB, LAB_MAC, audit};
use crate::args::ScCertStep;
use crate::args::password::{PasswordRefusal, PasswordSources};
use crate::commands::write::desk::open;
use crate::commands::write::sc_cert::send;
use crate::commands::write::sc_cert::tests::step;
use crate::core::guard::tier_tests::Typed;
use crate::core::guard::{Reason, Refusal};
use crate::heap::boxed;

/// The device's password for ReinitializeDevice.
const PASSWORD: &str = "lab-secret-24";

/// ReinitializeDevice's service choice.
const REINITIALIZE_DEVICE: u8 = 20;
/// WriteProperty's.
const WRITE_PROPERTY: u8 = 15;

fn reason(error: Box<dyn std::error::Error>) -> Reason {
    error
        .downcast::<Refusal>()
        .map(|r| r.reason)
        .unwrap_or_else(|e| panic!("{e}"))
}

#[tokio::test(start_paused = true)]
async fn a_step_goes_at_a_terminal_once_read_for() {
    let dir = tempfile::tempdir().unwrap();
    let site = site().await;
    let client = Arc::new(one_shot(&site).await);
    let workspace = workspace(dir.path(), true);
    let desk = open(&workspace, "sc-cert", "ops".into()).unwrap();
    let validate = step(&["validate", "--profile", "lab", "100", "2"]);
    let activate = step(&["activate", "--profile", "lab", "100", "2"]);

    for step in [&validate, &activate] {
        let mut piped = Typed::new(false, &[]);
        let sent = boxed(|| send(&client, &workspace, &desk, step, &mut piped)).await;
        assert_eq!(reason(sent.unwrap_err()), Reason::PersonOnly);
        assert!(piped.prompts.is_empty());
    }
    assert!(site.hub.services_to(&LAB_MAC).is_empty(), "nothing sent");

    let mut typed = Typed::new(true, &["100"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &validate, &mut typed)).await;
    let error = sent.unwrap_err().to_string();
    assert!(error.starts_with("sc-cert validate: "), "{error}");
    assert!(error.ends_with("; nothing was sent"), "{error}");
    assert!(typed.prompts.is_empty(), "not asked");

    let mut typed = Typed::new(true, &["100"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &activate, &mut typed)).await;
    let error = sent.unwrap_err().to_string();
    assert!(error.starts_with("sc-cert activate: "), "{error}");
    let services = site.hub.services_to(&LAB_MAC);
    assert!(!services.contains(&REINITIALIZE_DEVICE), "{services:?}");
    assert!(!services.contains(&WRITE_PROPERTY), "{services:?}");

    let records = audit(dir.path());
    let events: Vec<(&Value, &Value)> = records.iter().map(|r| (&r["event"], &r["step"])).collect();
    let sc_cert = json!("sc-cert");
    let (validated, activated) = (json!("validate"), json!("activate"));
    assert_eq!(
        events,
        [
            (&sc_cert, &validated),
            (&sc_cert, &activated),
            (&sc_cert, &validated),
            (&sc_cert, &activated),
        ]
    );
    for unsent in &records[2..] {
        assert_eq!(unsent["outcome"]["result"], "not-sent", "{unsent}");
    }
    site.stop().await;
}

/// Network Port 2 as a device at revision 24 shows it to the port read: a
/// BACnet/SC port naming Files 5 to 7, with changes `pending` or none. Its
/// SC_Primary_Hub_URI takes a write, as the library's own port's doesn't.
struct ScPort {
    pending: bool,
    primary_hub: String,
}

/// The primary hub [`ScPort`] starts with.
pub(super) const PRIMARY_HUB: &str = "wss://old.example:4443";

impl BACnetObject for ScPort {
    fn object_identifier(&self) -> ObjectIdentifier {
        ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap()
    }
    fn object_name(&self) -> &str {
        "SC port"
    }
    fn read_property(&self, property: P, index: Option<u32>) -> Result<PropertyValue, Error> {
        let file = |instance| {
            PropertyValue::ObjectIdentifier(
                ObjectIdentifier::new(ObjectType::FILE, instance).unwrap(),
            )
        };
        match (property, index) {
            (P::OBJECT_IDENTIFIER, None) => {
                Ok(PropertyValue::ObjectIdentifier(self.object_identifier()))
            }
            (P::OBJECT_NAME, None) => Ok(PropertyValue::CharacterString(self.object_name().into())),
            (P::OBJECT_TYPE, None) => {
                Ok(PropertyValue::Enumerated(ObjectType::NETWORK_PORT.to_raw()))
            }
            (P::NETWORK_TYPE, None) => Ok(PropertyValue::Enumerated(
                NetworkType::SECURE_CONNECT.to_raw(),
            )),
            (P::OPERATIONAL_CERTIFICATE_FILE, None) => Ok(file(5)),
            (P::ISSUER_CERTIFICATE_FILES, None) => Ok(PropertyValue::List(vec![file(6), file(7)])),
            (P::CHANGES_PENDING, None) => Ok(PropertyValue::Boolean(self.pending)),
            (P::SC_PRIMARY_HUB_URI, None) => {
                Ok(PropertyValue::CharacterString(self.primary_hub.clone()))
            }
            _ => Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            )),
        }
    }
    fn write_property(
        &mut self,
        property: P,
        _: Option<u32>,
        value: PropertyValue,
        _: Option<u8>,
    ) -> Result<(), Error> {
        if let (P::SC_PRIMARY_HUB_URI, PropertyValue::CharacterString(uri)) = (property, value) {
            self.primary_hub = uri;
            return Ok(());
        }
        Err(Error::protocol(
            ErrorClass::PROPERTY,
            ErrorCode::WRITE_ACCESS_DENIED,
        ))
    }
    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        let row = |property, conformance| {
            PropertyMetadata::new(
                property,
                conformance,
                None,
                PropertyWriteCapability::ReadOnly,
            )
        };
        let (required, optional) = (
            PropertyConformance::RequiredRead,
            PropertyConformance::Optional,
        );
        Cow::Owned(vec![
            row(P::OBJECT_IDENTIFIER, required),
            row(P::OBJECT_NAME, required),
            row(P::OBJECT_TYPE, required),
            row(P::NETWORK_TYPE, required),
            row(P::CHANGES_PENDING, required),
            row(P::OPERATIONAL_CERTIFICATE_FILE, optional),
            row(P::ISSUER_CERTIFICATE_FILES, optional),
            PropertyMetadata::new(
                P::SC_PRIMARY_HUB_URI,
                optional,
                None,
                PropertyWriteCapability::Always,
            ),
        ])
    }
}

/// The lab device at revision 24 with [`ScPort`], the stream Files it
/// names and File 8, which it doesn't, each holding `old`, taking
/// ReinitializeDevice with [`PASSWORD`], its port behaving as `quirks` say.
pub(super) async fn sc_site(pending: bool, quirks: Quirks) -> Site {
    let database = Some(sc_database(pending));
    let server = Server {
        database,
        password: Some(PASSWORD),
        quirks,
        ..Server::lab(100, LAB)
    };
    Site::start_with(vec![server], ClientLimits::default()).await
}

/// [`sc_site`]'s device, which has a Color Temperature object too.
pub(super) fn sc_database(pending: bool) -> ObjectDatabase {
    let identity = lab_identity(LAB).with_protocol_revision(ProtocolRevision::R24);
    let port = ScPort {
        pending,
        primary_hub: PRIMARY_HUB.into(),
    };
    let mut objects: Vec<Box<dyn BACnetObject>> = vec![
        Box::new(port),
        Box::new(ColorTemperatureObject::new(1, "CT-1").unwrap()),
    ];
    for instance in 5..=8 {
        let mut file = FileObject::new(instance, format!("FILE-{instance}"), "text/plain").unwrap();
        file.set_data(b"old".to_vec());
        objects.push(Box::new(file));
    }
    build_database_with_extra(&identity, objects).unwrap()
}

/// No source but the command line: the tests give `--password` a value.
struct OnTheLine;

impl PasswordSources for OnTheLine {
    fn env(&self) -> Option<std::ffi::OsString> {
        None
    }
    fn stdin(&mut self) -> &mut dyn BufRead {
        unreachable!("--password has its value")
    }
    fn prompt(&mut self) -> Result<String, PasswordRefusal> {
        unreachable!("--password has its value")
    }
}

/// `sc-cert activate` on port 2 of the lab device, with [`PASSWORD`].
fn activation() -> ScCertStep {
    let mut step = step(&[
        "activate",
        "--profile",
        "lab",
        "100",
        "2",
        "--password",
        PASSWORD,
    ]);
    let ScCertStep::Activate { password, .. } = &mut step else {
        unreachable!()
    };
    password.resolve(&mut OnTheLine).unwrap();
    step
}

/// With nothing pending on the port an activation is recorded as not sent:
/// neither ReinitializeDevice nor the password goes, and nothing is asked.
#[tokio::test(start_paused = true)]
async fn an_activation_with_nothing_pending_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let site = sc_site(false, Quirks::default()).await;
    let client = Arc::new(one_shot(&site).await);
    let workspace = workspace(dir.path(), true);
    let desk = open(&workspace, "sc-cert", "ops".into()).unwrap();
    let mut typed = Typed::new(true, &["100"]);
    let activate = activation();
    let sent = boxed(|| send(&client, &workspace, &desk, &activate, &mut typed)).await;
    let error = sent.unwrap_err().to_string();
    assert!(
        error.contains("network-port 2 has no pending changes"),
        "{error}"
    );
    assert!(typed.prompts.is_empty(), "not asked");
    let services = site.hub.services_to(&LAB_MAC);
    assert!(!services.contains(&REINITIALIZE_DEVICE), "{services:?}");
    let records = audit(dir.path());
    let [unsent] = records.as_slice() else {
        panic!("{records:?}");
    };
    assert_eq!(unsent["outcome"]["result"], "not-sent", "{unsent}");
    assert!(unsent.get("password").is_none(), "none went: {unsent}");
    site.stop().await;
}

/// With changes pending, an activation not confirmed is recorded as
/// declined; one confirmed by the typed instance is recorded as `sending`
/// before it goes with the password, which the device takes, then with
/// its outcome. The audit log names the password only as `[redacted]`.
#[tokio::test(start_paused = true)]
async fn an_activation_goes_with_its_password_kept_out_of_the_audit_log() {
    let dir = tempfile::tempdir().unwrap();
    let site = sc_site(true, Quirks::default()).await;
    let client = Arc::new(one_shot(&site).await);
    let workspace = workspace(dir.path(), true);
    let desk = open(&workspace, "sc-cert", "ops".into()).unwrap();
    let activate = activation();

    let mut wrong = Typed::new(true, &["101"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &activate, &mut wrong)).await;
    assert_eq!(reason(sent.unwrap_err()), Reason::NotConfirmed);
    let services = site.hub.services_to(&LAB_MAC);
    assert!(!services.contains(&REINITIALIZE_DEVICE), "{services:?}");
    assert!(!services.contains(&WRITE_PROPERTY), "{services:?}");

    let mut typed = Typed::new(true, &["100"]);
    let done = boxed(|| send(&client, &workspace, &desk, &activate, &mut typed))
        .await
        .unwrap();
    assert_eq!((done.device, done.step), (100, "activate"));
    assert_eq!(done.outcome, Outcome::Ack, "the device took the password");
    assert!(
        typed.prompts[0].contains("ACTIVATE_CHANGES"),
        "{:?}",
        typed.prompts
    );
    let services = site.hub.services_to(&LAB_MAC);
    let reinits = services.iter().filter(|s| **s == REINITIALIZE_DEVICE);
    assert_eq!(reinits.count(), 1, "{services:?}");

    let records = audit(dir.path());
    let events: Vec<(&Value, &Value)> = records.iter().map(|r| (&r["event"], &r["step"])).collect();
    let (sc_cert, sending, declined) = (json!("sc-cert"), json!("sending"), json!("declined"));
    let activated = json!("activate");
    assert_eq!(
        events,
        [
            (&declined, &activated),
            (&sending, &activated),
            (&sc_cert, &activated),
        ]
    );
    let last = &records[2];
    assert_eq!(last["outcome"], done.outcome.json(), "{last}");
    assert_eq!(last["device"], 100, "{last}");
    for record in &records[1..] {
        assert_eq!(record["password"], "[redacted]", "{record}");
    }
    let log = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    assert!(!log.contains(PASSWORD), "the password is in the audit log");
    site.stop().await;
}
