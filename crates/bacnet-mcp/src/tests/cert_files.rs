//! A File a device's BACnet/SC port keeps a certificate in is for a person
//! only over MCP (#3117): File_Size to one is refused as the strongest
//! group is, with or without a plan grant, alone or in a batch, before
//! anything is sent to it, and the revert of an entry for one is left for a
//! person. A File no port names keeps its tier. The ports are read once a
//! session for every write to the device. On paused time.

use std::borrow::Cow;

use bacnet_objects::file::FileObject;
use bacnet_objects::property_metadata::{
    PropertyConformance, PropertyMetadata, PropertyWriteCapability,
};
use bacnet_objects::traits::BACnetObject;
use bacnet_tool::safety::certs::{CERTIFICATE_FILE, UNADDRESSED};
use bacnet_tool::safety::ledger::{FILE, Ledger, Origin, Place, VERSION, testing};
use bacnet_tool::safety::{Effect, Gate, Occupancy, Planned, Stored, Tier, WriteSpec, run_id};
use bacnet_types::enums::{
    ConfirmedServiceChoice, ErrorClass, ErrorCode, NetworkType, ObjectType, PropertyIdentifier as P,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use serde_json::{Value, json};

use super::plan::{authorized, plan};
use super::writes::{audit, call, revert, slot, writes};
use super::{LAB, LAB_MAC, Lab};
use crate::policy::ArmMode;

/// What each File holds: 27 octets.
const PEM: &[u8] = b"-----BEGIN CERTIFICATE-----";

/// Network Port 2 of the lab device as the port read sees it: a BACnet/SC
/// port keeping its operational certificate in File 5 and its issuers' in
/// Files 6 and 7.
pub(super) struct ScPort;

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
            (P::CHANGES_PENDING, None) => Ok(PropertyValue::Boolean(false)),
            _ => Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            )),
        }
    }
    fn write_property(
        &mut self,
        _: P,
        _: Option<u32>,
        _: PropertyValue,
        _: Option<u8>,
    ) -> Result<(), Error> {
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
        ])
    }
}

impl Lab {
    /// The lab under `policy`, its device claiming revision 24, as one
    /// with a BACnet/SC port does ([`add_port`]).
    pub(super) async fn start_r24(policy: crate::Policy) -> Self {
        let zero = std::time::Duration::ZERO;
        Self::build(policy, zero, 0, false, false, super::Rev::R24).await
    }
}

/// [`ScPort`] on the lab device, with Files 5 to 8, each holding [`PEM`]:
/// the port names 5 to 7, and no port names 8.
pub(super) async fn add_port(lab: &Lab) {
    lab.add_object(Box::new(ScPort)).await;
    for instance in 5..=8 {
        let mut file = FileObject::new(instance, format!("FILE-{instance}"), "text/plain").unwrap();
        file.set_data(PEM.to_vec());
        lab.add_object(Box::new(file)).await;
    }
}

/// File `instance`'s File_Size on the lab device.
pub(super) async fn file_size(lab: &Lab, instance: u32) -> PropertyValue {
    let oid = ObjectIdentifier::new(ObjectType::FILE, instance).unwrap();
    let db = lab.server.database().read().await;
    db.get(&oid)
        .unwrap()
        .read_property(P::FILE_SIZE, None)
        .unwrap()
}

/// File_Size 0 for `object`, with no priority.
fn emptied(object: &str) -> Value {
    json!({ "device": LAB, "writes": [
        { "object": object, "property": "file-size", "value": 0 }] })
}

/// The refusal's reason and message.
fn refusal(reply: &Value) -> (String, String) {
    let body = &reply["structuredContent"];
    let text = |key: &str| body[key].as_str().unwrap_or_default().to_string();
    (text("reason"), text("message"))
}

/// How many times the client read the lab device's Object_List, whole or
/// an element at a time: once for each read of its ports.
fn object_list_reads(lab: &Lab) -> usize {
    let read = ConfirmedServiceChoice::READ_PROPERTY;
    let list = P::OBJECT_LIST.to_raw();
    (lab.frames.unicasts().iter())
        .filter(|frame| frame.mac.as_slice() == LAB_MAC)
        .filter_map(|frame| match frame.apdu() {
            bacnet_encoding::apdu::Apdu::ConfirmedRequest(request)
                if request.service_choice == read =>
            {
                bacnet_services::read_property::ReadPropertyRequest::decode(
                    &request.service_request,
                )
                .ok()
            }
            _ => None,
        })
        .filter(|request| {
            request.property_identifier.to_raw() == list && request.property_array_index.is_none()
        })
        .count()
}

/// Without a plan grant, File_Size to a File the port names is refused as
/// for a person only, saying why, and audited, with the File as it was; to
/// a File no port names it needs a verified approver, as any T3 write over
/// MCP does.
#[tokio::test(start_paused = true)]
async fn a_certificate_file_is_for_a_person_without_a_plan() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start_r24(writes(dir.path(), ArmMode::Elicit)).await;
    add_port(&lab).await;
    let reply = call(&mut lab, "bacnet_write", emptied("file:5"), json!({})).await;
    let (reason, message) = refusal(&reply);
    assert_eq!(reason, "person-only", "{reply}");
    assert!(message.contains(CERTIFICATE_FILE), "{message}");
    assert!(message.contains("bacnet TUI"), "{message}");
    assert_eq!(file_size(&lab, 5).await, PropertyValue::Unsigned(27));
    let records = audit(dir.path());
    let last = records.last().unwrap();
    assert_eq!(last["outcome"]["result"], "refused", "{last}");
    assert_eq!(last["outcome"]["why"]["reason"], "person-only", "{last}");

    let reply = call(&mut lab, "bacnet_write", emptied("file:8"), json!({})).await;
    assert_eq!(refusal(&reply).0, "needs-verified-approver", "{reply}");
    lab.stop().await;
}

/// Under a plan grant a batch that holds File_Size to a File the port
/// names is refused whole, as for a person only and before the plan is
/// asked: the other write in it isn't sent either. File_Size to a File no
/// port names stays outside every plan, as its tier comes from the File's
/// type. The port is read once for all three writes.
#[tokio::test(start_paused = true)]
async fn a_plan_batch_with_a_certificate_file_goes_nowhere() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Elicit);
    let mut grant = plan(10);
    grant.properties = vec![P::PRESENT_VALUE, P::FILE_SIZE];
    policy.writes.plan = authorized(dir.path(), grant);
    let mut lab = Lab::start_r24(policy).await;
    add_port(&lab).await;
    let batch = json!({ "device": LAB, "batch": true, "writes": [
        { "object": "ao:1", "value": 42.5, "priority": 12 },
        { "object": "file:6", "property": "file-size", "value": 0 }] });
    let reply = call(&mut lab, "bacnet_write", batch, json!({})).await;
    let (reason, message) = refusal(&reply);
    assert_eq!(reason, "person-only", "{reply}");
    assert!(message.contains(CERTIFICATE_FILE), "{message}");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Null, "nothing sent");
    assert_eq!(file_size(&lab, 6).await, PropertyValue::Unsigned(27));

    let reply = call(&mut lab, "bacnet_write", emptied("file:5"), json!({})).await;
    assert_eq!(refusal(&reply).0, "person-only", "{reply}");
    let reply = call(&mut lab, "bacnet_write", emptied("file:8"), json!({})).await;
    let (reason, message) = refusal(&reply);
    assert_eq!(reason, "outside-plan", "{reply}");
    assert!(message.contains("not object types"), "{message}");
    assert_eq!(file_size(&lab, 8).await, PropertyValue::Unsigned(27));
    assert_eq!(object_list_reads(&lab), 1, "the ports read once");
    lab.stop().await;
}

/// A ledger entry for File `instance`'s File_Size on the lab device, as
/// this principal's write of 0 over 27 would leave it.
fn file_entry(dir: &std::path::Path, instance: u32) -> u64 {
    let item = Planned {
        spec: WriteSpec {
            address: bacnet_ops::DeviceAddress::local(&LAB_MAC).unwrap(),
            device: LAB,
            object: ObjectIdentifier::new(ObjectType::FILE, instance).unwrap(),
            property: P::FILE_SIZE,
            index: None,
            value: Some("0".into()),
            priority: None,
        },
        priority: None,
        value: Stored {
            bytes: vec![0x21, 0x00],
            text: "0".into(),
        },
        commandable: false,
        before: Some(Stored {
            bytes: vec![0x21, 0x1B],
            text: "27".into(),
        }),
        occupancy: Occupancy::NotCommandable,
        effect: Effect::NotPresentValue,
        out_of_service: None,
        notes: Vec::new(),
        gate: Gate::Allowed(Tier::T3),
        why: None,
        person_only: None,
    };
    let mut ledger = Ledger::open(dir).unwrap();
    let id = testing::begin(
        &mut ledger,
        &item,
        run_id(),
        "t",
        Place::default(),
        &Origin::mcp("tester"),
    );
    ledger.save().unwrap();
    id
}

/// The revert of a File_Size write to a File the port names is a write to
/// it too: left for a person as `person-only`, saying why, audited, and
/// kept in the ledger, under a plan grant or without one. One to a File no
/// port names is left for the plan's own reason.
#[tokio::test(start_paused = true)]
async fn a_certificate_files_revert_is_left_for_a_person() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Elicit);
    let mut grant = plan(10);
    grant.properties = vec![P::FILE_SIZE];
    policy.writes.plan = authorized(dir.path(), grant);
    let mut lab = Lab::start_r24(policy).await;
    add_port(&lab).await;
    let held = file_entry(dir.path(), 7);
    let other = file_entry(dir.path(), 8);

    let reply = revert(&mut lab, json!({ "all": true })).await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    let body = &reply["structuredContent"];
    let skipped = body["skipped"].as_array().unwrap();
    let reason = |id: u64| {
        let skip = skipped.iter().find(|s| s["ledger_id"] == json!(id));
        skip.map(|s| (s["reason"].clone(), s["why"].as_str().unwrap().to_string()))
    };
    let (person, why) = reason(held).unwrap_or_else(|| panic!("{body}"));
    assert_eq!(person, json!("person-only"), "{body}");
    assert!(why.contains(CERTIFICATE_FILE), "{why}");
    assert_eq!(reason(other).unwrap().0, json!("outside-plan"), "{body}");
    let ledger = Ledger::open(dir.path()).unwrap();
    assert_eq!(ledger.entries().len(), 2, "both kept");
    let audited = audit(dir.path());
    let record = (audited.iter())
        .find(|r| r["event"] == "revert" && r["ledger_id"] == json!(held))
        .unwrap();
    assert_eq!(record["outcome"]["reason"], "person-only", "{record}");
    lab.stop().await;
}

/// An entry for a File's File_Size kept without an address, as a release
/// before #2560 wrote it, gives nowhere to read the device's ports, so its
/// revert is left for a person, saying so, with nothing read or sent.
#[tokio::test(start_paused = true)]
async fn a_file_entry_kept_without_an_address_is_left_for_a_person() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Elicit);
    let mut grant = plan(10);
    grant.properties = vec![P::FILE_SIZE];
    policy.writes.plan = authorized(dir.path(), grant);
    let mut lab = Lab::start_r24(policy).await;
    add_port(&lab).await;
    let entry = json!({
        "id": 1, "run": "4242-1763000000000", "at": "2026-11-13T10:00:00.000Z",
        "device": LAB, "object_type": 10, "instance": 8, "property": 42,
        "index": null, "priority": null, "commandable": false,
        "before": { "bytes": "211b", "text": "27" },
        "written": { "bytes": "2100", "text": "0" },
        "state": "applied", "kept": false, "seq": 1,
        "front_end": "mcp", "principal": "tester",
    });
    let ledger = json!({ "version": VERSION, "entries": [entry] });
    std::fs::write(dir.path().join(FILE), ledger.to_string()).unwrap();

    let reply = revert(&mut lab, json!({ "all": true })).await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    let skipped = &reply["structuredContent"]["skipped"][0];
    assert_eq!(skipped["reason"], "person-only", "{reply}");
    let why = skipped["why"].as_str().unwrap_or_default();
    assert!(why.contains(UNADDRESSED), "{why}");
    assert_eq!(object_list_reads(&lab), 0, "nothing read");
    assert_eq!(file_size(&lab, 8).await, PropertyValue::Unsigned(27));
    lab.stop().await;
}
