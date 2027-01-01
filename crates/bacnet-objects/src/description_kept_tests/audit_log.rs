//! The Audit Log keeps a written Description in its own snapshot (#2407):
//! schema version 4, written only while it holds one. The shared checks run
//! on it through [`cases`]; the ones here are the format's own: the slot's
//! version, and a log whose storage predates the version.

use bacnet_types::enums::ObjectType;

use super::*;
use crate::audit::test_support::stored;
use crate::audit::{AuditLogObject, AuditLogSnapshot};
use crate::log_persistence::LockPolicy;
use crate::snapshot::audit_log;

kept_object!(
    AuditLogObject,
    |log| Some(log),
    |log, text| log.set_description(text),
    |log| Some(log.clear_written_description())
);

/// The state a log already saved, with logging off so Buffer_Size takes a
/// write, and `description` as its Description: a log opened on it saves
/// nothing until a write.
fn saved_state(description: Option<String>) -> AuditLogSnapshot {
    AuditLogSnapshot {
        object_identifier: oid(ObjectType::AUDIT_LOG),
        generation: 1,
        capacity: 8,
        log_enable: false,
        total_record_count: 0,
        records: Vec::new(),
        completed_receipts: Vec::new(),
        description,
    }
}

/// The tag and schema version 0.16 wrote `saved` under: the tag stays
/// `RBALOG01`, so the version is what a Description changes. This build
/// writes version 5 either way; the state's own version still tells
/// whether it holds one.
fn tag(saved: &AuditLogSnapshot) -> [u8; 8] {
    tag_of(audit_log::encode(saved).map(|octets| octets[2..].to_vec()))
}

/// The Audit Log on storage that counts its journal syncs: a kept write
/// is one.
struct AuditCase {
    storage: Arc<Counted>,
}

impl AuditCase {
    fn stored(&self) -> AuditLogSnapshot {
        stored(&self.storage.files, oid(ObjectType::AUDIT_LOG))
            .unwrap()
            .expect("an image")
    }
}

impl Kept for AuditCase {
    fn open(&self) -> Box<dyn KeptObject> {
        self.try_open().unwrap()
    }
    fn try_open(&self) -> Result<Box<dyn KeptObject>, Error> {
        Ok(Box::new(AuditLogObject::new(
            1,
            "AL",
            8,
            Arc::clone(&self.storage) as _,
            LockPolicy::Require,
        )?))
    }
    fn saves(&self) -> usize {
        self.storage.syncs() as usize
    }
    /// The next storage step fails, once: the write that takes it is
    /// refused.
    fn fail(&self, fail: bool) {
        if fail {
            self.storage.fail_next();
        }
    }
    fn saved_description(&self) -> Option<String> {
        self.stored().description
    }
    fn other(&self) -> (P, PropertyValue) {
        (P::BUFFER_SIZE, PropertyValue::Unsigned(4))
    }
    fn has_setter(&self) -> bool {
        true
    }
    fn clears(&self) -> bool {
        true
    }
    fn saved_tag(&self) -> Option<[u8; 8]> {
        Some(tag(&self.stored()))
    }
}

/// The Audit Log, on storage holding `saved` as its Description, as 0.16
/// left it.
pub(super) fn cases(saved: Option<&str>) -> Vec<Box<dyn Kept>> {
    let state = saved_state(saved.map(String::from));
    let image = match audit_log::encode(&state) {
        Ok(image) => image,
        Err(_) => {
            // Past the cap the codec refuses to encode: the image's last
            // field is the text, behind its 32-bit length.
            let saved = saved.expect("only a Description fails to encode");
            let kept = &saved[..16 * 1024];
            let mut image = audit_log::encode(&saved_state(Some(kept.into()))).unwrap();
            let extra = &saved.as_bytes()[kept.len()..];
            let end = image.len() - 4;
            let length_at = end - kept.len() - 4;
            image[length_at..length_at + 4].copy_from_slice(&(saved.len() as u32).to_be_bytes());
            image.splice(end..end, extra.iter().copied());
            let payload = (image.len() - 4 - 26) as u32;
            image[22..26].copy_from_slice(&payload.to_be_bytes());
            reseal(&mut image);
            image
        }
    };
    let files = MemoryLogFiles::new();
    files.set_slot(1, Some(image));
    vec![Box::new(AuditCase {
        storage: Counted::on(&files),
    })]
}

/// A slot holding a written Description is schema version 4; the same log
/// without one writes version 3, octet for octet what it wrote before.
#[test]
fn only_a_described_slot_takes_version_4() {
    let plain = saved_state(None);
    let octets = audit_log::encode(&plain).unwrap();
    assert_eq!(octets[8..10], audit_log::VERSION.to_be_bytes());
    assert_eq!(audit_log::VERSION, 3);
    let described = saved_state(Some("lobby".into()));
    let described_octets = audit_log::encode(&described).unwrap();
    assert_eq!(
        described_octets[8..10],
        audit_log::VERSION_WITH_DESCRIPTION.to_be_bytes()
    );
    assert_eq!(audit_log::VERSION_WITH_DESCRIPTION, 4);
    let object = oid(ObjectType::AUDIT_LOG);
    assert_eq!(
        audit_log::decode(object, &described_octets).unwrap(),
        described
    );
    assert_eq!(audit_log::decode(object, &octets).unwrap(), plain);
}

/// Storage a release before #2407 saved has no Description: the log opens
/// on it, serves the configured text, and stores none until a peer writes
/// one.
#[test]
fn a_log_saved_before_the_description_was_kept_opens() {
    let files = MemoryLogFiles::new();
    files.set_slot(1, Some(audit_log::encode(&saved_state(None)).unwrap()));
    let mut log = AuditLogObject::new(
        1,
        "AL",
        8,
        crate::audit::test_support::storage(&files),
        LockPolicy::Require,
    )
    .unwrap();
    let saved = || stored(&files, oid(ObjectType::AUDIT_LOG)).unwrap().unwrap();
    log.set_description("configured");
    assert_eq!(description(&log), text("configured"));
    write(&mut log, P::BUFFER_SIZE, PropertyValue::Unsigned(4)).unwrap();
    assert_eq!(saved().description, None);
    write(&mut log, P::DESCRIPTION, text("lobby")).unwrap();
    assert_eq!(log.written_description(), Some("lobby"));
    let saved = saved();
    assert_eq!(saved.description.as_deref(), Some("lobby"));
    assert_eq!(saved.capacity, 4);
}

/// A slot of version 4 that holds no Description, or one past the cap, is
/// refused: no save writes either.
#[test]
fn a_version_4_slot_must_hold_a_description_within_its_cap() {
    let object = oid(ObjectType::AUDIT_LOG);
    // Version 3's octets under version 4's number, sealed again.
    let mut octets = audit_log::encode(&saved_state(None)).unwrap();
    octets[8..10].copy_from_slice(&4u16.to_be_bytes());
    reseal(&mut octets);
    let error = audit_log::decode(object, &octets).unwrap_err();
    assert!(error.is_damage(), "{error}");

    let long = "d".repeat(16 * 1024 + 1);
    assert!(audit_log::encode(&saved_state(Some(long.clone()))).is_err());
    let mut octets = audit_log::encode(&saved_state(Some("d".repeat(16 * 1024)))).unwrap();
    // Grow the stored length past the cap, with the text to match.
    let at = octets.len() - 4 - 16 * 1024 - 4;
    octets.truncate(octets.len() - 4);
    octets[at..at + 4].copy_from_slice(&(16 * 1024 + 1u32).to_be_bytes());
    octets.push(b'd');
    let payload = (octets.len() - 26) as u32;
    octets[22..26].copy_from_slice(&payload.to_be_bytes());
    octets.extend_from_slice(&[0; 4]);
    reseal(&mut octets);
    let error = audit_log::decode(object, &octets).unwrap_err();
    assert!(error.is_damage(), "{error}");
}

/// Write a slot's CRC-32 again for what it holds.
fn reseal(octets: &mut [u8]) {
    let end = octets.len() - 4;
    let checksum = crate::durable::crc32(&octets[..end]);
    octets[end..].copy_from_slice(&checksum.to_be_bytes());
}
