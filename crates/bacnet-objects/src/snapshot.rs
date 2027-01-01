//! The persisted snapshot formats, for storage an application brings
//! (#2047).
//!
//! Each durable object keeps its state through a storage trait, such as
//! [`LogStorage`] or [`WriteConfigPersistence`], and the hosted build
//! ships a file backend for each. A device without std, or with storage of
//! its own (flash, EEPROM, a database row), implements the trait itself.
//! This module gives it the same octets the file backends write, so state
//! saved by one can be loaded by the other, and a backend needn't invent a
//! format. It needs only `alloc`.
//!
//! Each format has a module with `encode`, which returns the octets to
//! store, and `decode`, which takes them back, plus its magic tag and
//! version as constants. Both refuse with a [`PersistenceError`], whose
//! [`kind`](PersistenceError::kind) says why: octets cut short, a version or
//! kind this build doesn't read, a snapshot of another object, or a value
//! no save writes, treated as damage. `decode` checks everything `encode`
//! does, so whatever loads saves again. The stack's error carries it as
//! `Error::Persistence`, which is what the storage traits return; a backend
//! of the application's own reports its own failure there with
//! [`PersistenceError::new`], of kind `BackendFailed`.
//!
//! A backend that keeps two copies, as the log and Audit Log file backends
//! keep two slots, gets the file backend's choice between them from
//! [`log::newest`] and [`audit_log::newest`]. Those choose between whole
//! images. A log that keeps a [`journal`] beside its slots is read with
//! [`log::recover`] or [`audit_log::recover`], which also replay the
//! journal; `audit_log::newest` refuses the image of such a log (version 5)
//! as an unknown version, and `log::newest` cannot tell one.
//!
//! | Module | Snapshot | Tag | Versions read (written) | File backend |
//! | --- | --- | --- | --- | --- |
//! | [`log`] | [`LogSnapshot`] | `RBLOGS01` | 1, 2, 3, 4 (4) | `FileLogStorage`, one slot of two, beside the [`journal`] |
//! | [`audit_log`] | [`AuditLogSnapshot`] | `RBALOG01` | 1 to 5 (5) | `FileLogStorage`, one slot of two, beside the [`journal`] |
//! | [`write_config`] | [`WriteConfigSnapshot`] | `RBNWCF01` | kinds 1 to 6 (2 to 6) | `FileWriteConfigPersistence` |
//! | [`notification_class`] | [`NotificationClassSnapshot`] | `RBNNCL01` | 1, 2 (1, 2) | `FileNotificationClassPersistence` |
//! | [`notification_forwarder`] | [`ForwarderSnapshot`] | `RBNFWD01` | 1, 2 (1, 2) | `FileNotificationForwarderPersistence` |
//! | [`tags`] | [`TagsSnapshot`] | `RBNTAG01` | 1, 2, 3 (1, 2, 3) | `FileTagsPersistence` |
//! | [`color`] | [`ColorOutputSnapshot`] | `RBNCLR02` | 1 (`RBNCLR01`), 2, 3 (2, 3) | `FileColorOutputPersistence` |
//! | [`access_rights`] | [`AccessRightsSnapshot`] | `RBNACR01` | 1, 2 (1, 2) | `FileAccessRightsPersistence` |
//! | [`load_control`] | [`LoadControlSnapshot`] | `RBNLCT02` | 1 (`RBNLCT01`), 2 (1, 2) | `FileLoadControlPersistence` |
//! | [`sc_port`] | [`ScPortSnapshot`] | `RBNSCP01` | 1 (1) | `FileScPortPersistence` |
//!
//! The two logs' files write their newest version for every image (#2921),
//! which 0.16 refuses. In the one-file formats a written Description (#2364)
//! takes a version (or kind) of its own: write configuration kind 5, the colour
//! output's version 3, and version 2 of the Notification Class, Notification
//! Forwarder, Tags and Access Rights formats (a Load Control's has a place for
//! one in each version). Only a snapshot holding one is written that way, so a
//! snapshot without one keeps the octets an earlier release wrote, and a
//! release that predates the version refuses one with it as
//! [`UnknownVersion`](PersistenceErrorKind::UnknownVersion) or
//! [`UnknownKind`](PersistenceErrorKind::UnknownKind). A written event
//! algorithm parameter (#2331) takes write configuration kind 6 the same way, a
//! written Shed_Levels element (#2502) the Load Control's version 2, and a
//! Device's written zone half (#2395) the Tags format's version 3.
//!
//! The one-file formats share a header: the eight-octet tag, which names the
//! format and its version, then the four-octet identifier of the object the
//! file belongs to. Their `encode` and `decode` take that object first. A
//! newer version of a format's tag, or a kind this build doesn't know, is
//! [`UnknownVersion`](PersistenceErrorKind::UnknownVersion) or
//! [`UnknownKind`](PersistenceErrorKind::UnknownKind), never damage.
//!
//! [`journal`] is the format of the journal a durable log keeps beside its
//! two slots (#2921): its header, transactions and replay.
//!
//! # Stability
//!
//! The promise covers the octets: a later release keeps loading what an
//! earlier release wrote. A format may gain versions and kinds, and a
//! backend that stores the octets as they are needs no change for that. A
//! format version stops loading only in a release whose changelog carries a
//! migration note saying so. A snapshot an older release can't read (a
//! newer version or kind) is refused with
//! [`UnknownVersion`](PersistenceErrorKind::UnknownVersion) or
//! [`UnknownKind`](PersistenceErrorKind::UnknownKind) rather than loaded in
//! part.
//!
//! The Rust snapshot types are ordinary API and follow the crate's usual
//! rules: a field added to one is a breaking change to the Rust API, even
//! when the octets stay readable.
//!
//! # A backend of your own
//!
//! A Channel's written configuration kept in a flash sector, here a
//! `Vec<u8>` (empty while erased). A firmware image would erase and program
//! the sector where this one replaces the vector.
//!
//! ```
//! use std::sync::Mutex;
//!
//! use bacnet_objects::snapshot::write_config;
//! use bacnet_objects::write_config::{
//!     ChannelWriteConfig, WriteConfigPersistence, WriteConfigSnapshot,
//! };
//! use bacnet_types::enums::ObjectType;
//! use bacnet_types::error::Error;
//! use bacnet_types::primitives::ObjectIdentifier;
//!
//! struct FlashSector(Mutex<Vec<u8>>);
//!
//! impl WriteConfigPersistence for FlashSector {
//!     fn load(&self, object: ObjectIdentifier) -> Result<Option<WriteConfigSnapshot>, Error> {
//!         let sector = self.0.lock().unwrap();
//!         if sector.is_empty() {
//!             return Ok(None);
//!         }
//!         write_config::decode(object, &sector)
//!             .map(Some)
//!             .map_err(Error::from)
//!     }
//!
//!     fn save(&self, object: ObjectIdentifier, snapshot: &WriteConfigSnapshot) -> Result<(), Error> {
//!         let octets = write_config::encode(object, snapshot)
//!             .map_err(Error::from)?;
//!         *self.0.lock().unwrap() = octets;
//!         Ok(())
//!     }
//! }
//!
//! let flash = FlashSector(Mutex::new(Vec::new()));
//! let channel = ObjectIdentifier::new(ObjectType::CHANNEL, 1)?;
//! assert_eq!(flash.load(channel)?, None);
//!
//! let mut config = ChannelWriteConfig::default();
//! config.channel_number = Some(12);
//! let written = WriteConfigSnapshot::Channel(config);
//! flash.save(channel, &written)?;
//! assert!(flash.0.lock().unwrap().starts_with(&write_config::MAGIC));
//! assert_eq!(flash.load(channel)?, Some(written));
//! # Ok::<(), Error>(())
//! ```
//!
//! [`LogStorage`]: crate::log_persistence::LogStorage
//! [`LogSnapshot`]: crate::log_persistence::LogSnapshot
//! [`AuditLogSnapshot`]: crate::audit::AuditLogSnapshot
//! [`WriteConfigPersistence`]: crate::write_config::WriteConfigPersistence
//! [`WriteConfigSnapshot`]: crate::write_config::WriteConfigSnapshot
//! [`NotificationClassSnapshot`]: crate::notification_class::NotificationClassSnapshot
//! [`ForwarderSnapshot`]: crate::notification_forwarder::ForwarderSnapshot
//! [`TagsSnapshot`]: crate::object_profile::TagsSnapshot
//! [`ColorOutputSnapshot`]: crate::color::ColorOutputSnapshot
//! [`AccessRightsSnapshot`]: crate::access_control::AccessRightsSnapshot
//! [`LoadControlSnapshot`]: crate::load_control::LoadControlSnapshot
//! [`ScPortSnapshot`]: crate::network_port::ScPortSnapshot

pub mod access_rights;
pub mod audit_log;
pub mod color;
pub(crate) mod framing;
pub mod journal;
pub mod load_control;
pub mod log;
pub mod notification_class;
pub mod notification_forwarder;
pub mod sc_port;
pub mod tags;
pub mod write_config;

use alloc::vec::Vec;

// The codecs here return the stack's persisted-state error (#1833); its
// home is `bacnet_types::error`, so this crate names it from there.
pub(crate) use bacnet_types::error::{PersistenceError, PersistenceErrorKind};

/// Damage, described by `detail`: the codecs' shorthand.
pub(crate) const fn damaged(detail: &'static str) -> PersistenceError {
    PersistenceError::new(PersistenceErrorKind::Damaged, detail)
}

/// Octets that end early.
pub(crate) const fn truncated(detail: &'static str) -> PersistenceError {
    PersistenceError::new(PersistenceErrorKind::Truncated, detail)
}

/// A value the format can't keep, refused on encode.
pub(crate) const fn refused_on_encode(detail: &'static str) -> PersistenceError {
    PersistenceError::new(PersistenceErrorKind::RefusedOnEncode, detail)
}

/// A storage backend's failure, with no OS error behind it.
pub(crate) const fn backend_failed(detail: &'static str) -> PersistenceError {
    PersistenceError::new(PersistenceErrorKind::BackendFailed, detail)
}

/// Decide a tie: two slots whose images, `held` and `found` as each
/// encodes in today's schema, have one generation. A tie is one image
/// written twice, so the octets decide it, never a comparison of values
/// (a record holding a NaN matches itself; -0.0 differs from +0.0).
/// Returns the damage of each, `held`'s first: an image that does not
/// encode is damaged, and is passed over as one that does not decode is.
/// Two that encode to different octets are refused as damage, in
/// `format`.
pub(crate) fn tie(
    held: Result<Vec<u8>, PersistenceError>,
    found: Result<Vec<u8>, PersistenceError>,
    format: &'static str,
) -> Result<[Option<PersistenceError>; 2], PersistenceError> {
    let damage = |error: PersistenceError| error.with_kind(PersistenceErrorKind::Damaged);
    match (held, found) {
        (Ok(held), Ok(found)) if held == found => Ok([None, None]),
        (Ok(_), Ok(_)) => {
            Err(damaged("slots hold different snapshots of one generation").in_format(format))
        }
        (held, found) => Ok([held.err().map(damage), found.err().map(damage)]),
    }
}

#[cfg(test)]
mod audit_log_tests;
#[cfg(test)]
mod described_tests;
#[cfg(test)]
mod description_tests;
#[cfg(test)]
pub(crate) mod enrollment_parameters_tests;
#[cfg(test)]
mod one_file_tests;
#[cfg(test)]
mod parameter_list_tests;
#[cfg(test)]
mod parameters_tests;
#[cfg(test)]
mod reporting_tests;
#[cfg(test)]
mod slot_tests;
#[cfg(test)]
mod state_text_tests;
#[cfg(test)]
mod tests;
