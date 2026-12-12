//! Storage for a BACnet/SC port's activated certificates and direct-connect
//! settings (#2852, design note §6.6).
//!
//! From revision 24 a peer the application allows can replace a BACnet/SC
//! port's operational certificate and its issuers (Addendum 135-2020cc,
//! Clauses 12.56.Y24 and Y25), which decides whom the device trusts. A
//! device keeps what was activated across a restart in storage the
//! application gives it, an [`ScPortPersistence`].
//!
//! **What is stored** is public material: the certificates in PEM and the
//! two direct-connect settings ([`ScPortSnapshot`]). The private key is
//! never stored here, in any form; it stays where the application
//! provisioned it. Values that wait for activation are not stored either.
//!
//! **A save is complete only once it is durable.** A removed issuer must
//! stay removed, so the file backend (`FileScPortPersistence`, with std)
//! fails a save whose rename it could not make durable, where the other
//! file backends log and carry on.
//!
//! Nothing reads this storage on its own: whatever loads a snapshot checks
//! it before anything uses it, and a snapshot that fails those checks
//! refuses the start. It never falls back to other certificates.

use crate::prelude::*;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;

/// What a BACnet/SC port keeps across a restart: the certificates and the
/// direct-connect settings last activated. Public material only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScPortSnapshot {
    /// The operational certificate, one certificate in PEM.
    pub operational_certificate: Vec<u8>,
    /// The two issuer certificates, each one certificate in PEM; an empty
    /// slot is empty.
    pub issuer_certificates: [Vec<u8>; 2],
    /// Whether the port initiates direct connections.
    pub direct_initiate: bool,
    /// Whether the port accepts direct connections.
    pub direct_accept: bool,
}

/// Application-owned storage for one BACnet/SC port's activated
/// certificates and direct-connect settings.
///
/// A save is called with no database guard held, and must return only once
/// the snapshot is durable: an implementation that cannot make it so
/// returns an error and keeps what it held, and the activation that asked
/// is then refused. An implementation never stores a private key; the
/// snapshot has none to give it.
pub trait ScPortPersistence: Send + Sync {
    /// What was last saved for `port`, or `None` when nothing was saved.
    fn load(&self, port: ObjectIdentifier) -> Result<Option<ScPortSnapshot>, Error>;

    /// Durably replace what is saved for `port` with `snapshot`.
    fn save(&self, port: ObjectIdentifier, snapshot: &ScPortSnapshot) -> Result<(), Error>;
}

#[cfg(feature = "std")]
pub use file::FileScPortPersistence;

#[cfg(feature = "std")]
mod file {
    use std::fs::{self, OpenOptions};
    use std::io::{self, ErrorKind, Read as _};
    use std::path::{Path, PathBuf};

    use bacnet_types::durable::{self, DirectorySync, Options};
    use bacnet_types::error::Refusal;

    use super::*;
    use crate::snapshot::sc_port::{self as format, MAX_LEN};

    /// A file holding one BACnet/SC port's activated certificates and
    /// direct-connect settings, replaced whole on each save.
    ///
    /// - **Saving.** The new contents go to a temporary file beside the
    ///   target, created new and, on Unix, with mode 0600; it is
    ///   synchronized, renamed over the target, and the directory is
    ///   synchronized ([`bacnet_types::durable::publish`]). A rename
    ///   replaces a link at the target and never writes through one. A
    ///   failure at any step fails the save. That includes the directory
    ///   sync, and a filesystem that cannot synchronize a directory: the
    ///   new file may then be in place, but a power loss could bring the
    ///   old one back, and with it an issuer that was removed. The caller
    ///   saves the state it serves again, or refuses to go on.
    /// - **Loading.** The file is opened as itself, never through a link,
    ///   and must be a regular file within the format's size; anything else
    ///   is an error, not an empty store. Only a path that holds nothing is
    ///   `None`.
    /// - **Windows.** The file takes its directory's inherited permissions:
    ///   keep it in a directory only the device's account can write to.
    ///   std has no directory handle to synchronize there, so the rename's
    ///   durability is the filesystem journal's.
    ///
    /// The file holds what [`snapshot::sc_port::encode`] returns; that
    /// module documents the format. It does not coordinate between
    /// processes.
    ///
    /// [`snapshot::sc_port::encode`]: crate::snapshot::sc_port::encode
    #[derive(Clone, Debug)]
    pub struct FileScPortPersistence {
        path: PathBuf,
    }

    impl FileScPortPersistence {
        /// Keep the port's state in the file at `path`. Refuses an empty
        /// path.
        pub fn new(path: impl AsRef<Path>) -> Result<Self, Error> {
            let path = path.as_ref();
            if path.as_os_str().is_empty() {
                return Err(Error::InvalidConfig(Refusal::new(
                    "BACnet/SC port persistence path must not be empty",
                )));
            }
            Ok(Self {
                path: path.to_path_buf(),
            })
        }

        /// The file the port's state is kept in.
        pub fn path(&self) -> &Path {
            &self.path
        }

        /// Save, synchronizing the directory with `sync`.
        pub(super) fn save_synced_by(
            &self,
            port: ObjectIdentifier,
            snapshot: &ScPortSnapshot,
            sync: impl FnOnce(&Path) -> io::Result<DirectorySync>,
        ) -> Result<(), Error> {
            let octets = format::encode(port, snapshot)?;
            if let Some(parent) =
                (self.path.parent()).filter(|parent| !parent.as_os_str().is_empty())
            {
                fs::create_dir_all(parent)?;
            }
            let options = Options::replace().owner_only();
            match durable::publish_synced_by(&self.path, &octets, options, sync) {
                // Windows: see the type's documentation.
                Ok(DirectorySync::Synced | DirectorySync::NotOnThisPlatform) => Ok(()),
                // In place, but not known to survive a power loss.
                Ok(DirectorySync::Unsupported(error)) => Err(error.into()),
                Err(error) => Err(error.into_io_error().into()),
            }
        }
    }

    impl ScPortPersistence for FileScPortPersistence {
        fn load(&self, port: ObjectIdentifier) -> Result<Option<ScPortSnapshot>, Error> {
            let mut options = OpenOptions::new();
            let file = match durable::open_as_itself(options.read(true), &self.path) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            if !file.metadata()?.is_file() {
                return Err(Error::InvalidConfig(Refusal::text(format!(
                    "{}: a BACnet/SC port's stored state must be a regular file",
                    self.path.display()
                ))));
            }
            let mut octets = Vec::new();
            file.take(MAX_LEN as u64 + 1).read_to_end(&mut octets)?;
            format::decode(port, &octets)
                .map(Some)
                .map_err(|error| Error::from(error).with_context(&self.path.display().to_string()))
        }

        fn save(&self, port: ObjectIdentifier, snapshot: &ScPortSnapshot) -> Result<(), Error> {
            self.save_synced_by(port, snapshot, durable::sync_parent)
        }
    }
}

#[cfg(all(test, feature = "std"))]
#[path = "sc_persistence_tests.rs"]
mod tests;
