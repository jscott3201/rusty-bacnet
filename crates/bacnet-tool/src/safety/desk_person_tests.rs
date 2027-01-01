//! The desk's own check of who sends a change for a person only (#3117),
//! against the scripted device: whatever approved it, a write or revert
//! for a person only goes for a person's caller alone, with nothing sent
//! for any other and the refusal recorded; and a write to a Network Port's
//! certificate File references drops what the session knew of the device.

use crate::safety::certs::{self, CertFiles};

use super::*;

/// A caller at an armed session: a person's (the TUI, the one-shot CLI)
/// or not (an agent over MCP), with the session's memory of the ports.
struct Session {
    person: bool,
    known: CertFiles,
}

impl Session {
    fn new(person: bool) -> Self {
        Self {
            person,
            known: CertFiles::new(),
        }
    }
}

impl Caller for Session {
    fn level(&self) -> Level {
        Level::Armed { dangerous: false }
    }
    fn refusal(&self) -> Option<String> {
        None
    }
    fn may_look(&self) -> bool {
        true
    }
    fn person(&self) -> bool {
        self.person
    }
    fn cert_files(&self) -> Option<&CertFiles> {
        Some(&self.known)
    }
}

/// AO:1's write of 5 at priority 12 at A, planned, retargeted to `object`'s
/// `property` (with no priority but to Present_Value) and, for
/// `person_only`, raised as the desk's read of the ports would raise it.
async fn planned(
    desk: &Desk,
    lab: &Lab,
    (object, property): (ObjectIdentifier, PropertyIdentifier),
    person_only: Option<&'static str>,
) -> Preview {
    lab.client.add_device(DEVICE, &A).await.unwrap();
    let specs = [spec(at(&A))];
    let mut preview = desk
        .prepare(&lab.client, &lab.rate, &Armed, &specs, false, false)
        .await
        .unwrap();
    let item = &mut preview.items[0];
    (item.spec.object, item.spec.property) = (object, property);
    item.person_only = person_only;
    if property != PropertyIdentifier::PRESENT_VALUE {
        // Only Present_Value goes to a slot.
        (item.spec.priority, item.priority, item.commandable) = (None, None, false);
    }
    preview
}

/// A write for a person only goes for a person's caller alone: for any
/// other the desk records it as not sent, saying it is for a person only,
/// and sends nothing, whatever approved it before `commit`.
#[tokio::test(start_paused = true)]
async fn a_write_for_a_person_only_goes_for_a_person_alone() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
    let target = (ao1(), PropertyIdentifier::PRESENT_VALUE);
    let preview = planned(&desk, &lab, target, Some(certs::CERTIFICATE_FILE)).await;
    lab.sent.clear();

    let agent = Session::new(false);
    let done = desk.commit(&lab.client, &lab.rate, &agent, &preview).await;
    let Outcome::NotSent(why) = &done[0].outcome else {
        panic!("{done:?}");
    };
    assert!(
        why.ends_with(&format!(
            "is for a person only: {}",
            certs::CERTIFICATE_FILE
        )),
        "{why}"
    );
    assert!(requests(&lab.sent).is_empty(), "nothing sent");
    assert!(desk.entries().is_empty(), "nothing in the ledger");
    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let last: serde_json::Value = serde_json::from_str(audit.lines().last().unwrap()).unwrap();
    assert_eq!(last["outcome"]["result"], "not-sent", "{last}");

    let person = Session::new(true);
    let done = desk.commit(&lab.client, &lab.rate, &person, &preview).await;
    assert_eq!(done[0].outcome, Outcome::Ack, "{done:?}");
}

/// The revert of a write to the table's strongest group is a write to it
/// too: the desk leaves it, and sends nothing, for any caller but a
/// person's, before it reads the target; a person's goes on to read it.
/// (The scripted device answers that read with its identity, so the revert
/// stops there; what matters is that it was asked.)
#[tokio::test(start_paused = true)]
async fn a_revert_for_a_person_only_goes_for_a_person_alone() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
    let command = ObjectIdentifier::new(ObjectType::COMMAND, 1).unwrap();
    let target = (command, PropertyIdentifier::PRESENT_VALUE);
    let preview = planned(&desk, &lab, target, None).await;
    let person = Session::new(true);
    let done = desk.commit(&lab.client, &lab.rate, &person, &preview).await;
    assert_eq!(done[0].outcome, Outcome::Ack, "{done:?}");
    lab.sent.clear();

    let agent = Session::new(false);
    let done = desk.revert(&lab.client, &lab.rate, &agent, |_| true).await;
    let Outcome::NotSent(why) = &done[0].outcome else {
        panic!("{done:?}");
    };
    assert!(why.contains("is for a person only"), "{why}");
    assert!(
        requests(&lab.sent).is_empty(),
        "nothing sent, not even a read"
    );
    assert_eq!(desk.entries().len(), 1, "the entry stays");

    let done = desk.revert(&lab.client, &lab.rate, &person, |_| true).await;
    let rp = ConfirmedServiceChoice::READ_PROPERTY;
    assert_eq!(requests(&lab.sent), [(rp, A.to_vec())], "{done:?}");
}

/// A write through the desk to what the read reads of a Network Port has
/// the session read the device again before its next File write, whatever
/// came of it, the Files it named before kept beside the new; a write
/// elsewhere leaves what was known. Each reference the desk can send is
/// covered: the issuers' Files, the signing request's File, the network
/// type. (Operational_Certificate_File alone is numbered past what the
/// ledger records, so no front end writes it.)
#[tokio::test(start_paused = true)]
async fn a_write_to_the_port_references_drops_what_was_known() {
    use PropertyIdentifier as P;
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
    let caller = Session::new(true);
    let file = |instance| ObjectIdentifier::new(ObjectType::FILE, instance).unwrap();
    let key = (DEVICE, at(&A));
    let known =
        |files: Vec<ObjectIdentifier>| caller.known.or_read(key.clone(), async move { Ok(files) });
    assert_eq!(&*known(vec![file(5)]).await.unwrap(), [file(5)].as_slice());

    let elsewhere = (ao1(), P::PRESENT_VALUE);
    let preview = planned(&desk, &lab, elsewhere, None).await;
    desk.commit(&lab.client, &lab.rate, &caller, &preview).await;
    let kept = known(Vec::new()).await.unwrap();
    assert_eq!(&*kept, [file(5)].as_slice(), "kept");

    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap();
    let references = [
        P::ISSUER_CERTIFICATE_FILES,
        P::CERTIFICATE_SIGNING_REQUEST_FILE,
        P::NETWORK_TYPE,
    ];
    let mut named = vec![file(5)];
    for (new, property) in (10..).zip(references) {
        let preview = planned(&desk, &lab, (port, property), None).await;
        let done = desk.commit(&lab.client, &lab.rate, &caller, &preview).await;
        assert_eq!(done[0].outcome, Outcome::Ack, "{property}: {done:?}");
        let again = known(vec![file(new)]).await.unwrap();
        named.insert(0, file(new));
        assert_eq!(
            &*again,
            named.as_slice(),
            "{property}: read again, old Files kept"
        );
    }
}
