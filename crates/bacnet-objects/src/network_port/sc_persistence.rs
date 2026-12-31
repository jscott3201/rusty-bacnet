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
//! refuses a save whose rename it could not make durable, on every
//! platform, where the other file backends log and carry on.
//!
//! **Storage that can never make a save durable says so**
//! ([`ScPortSaveError::NeverDurable`]), and a server that claims revision
//! 24 does not start on it: a change a peer activates could not outlive a
//! restart (Decision (maintainer, 2026-12-16)). The file backend is that on
//! a file system that can't synchronize a directory, on a Unix-like system
//! it has no checked open for, and on a platform that is neither Unix nor
//! Windows. A device there supplies its own [`ScPortPersistence`], or
//! claims revision 23. On Windows its saves are durable: the rename is
//! written through to the disk (#3078).
//!
//! **Whoever can write the stored state decides whom the device trusts**,
//! on every platform: the issuer certificates in it are the device's trust
//! anchors after the next start. Give the storage, and for a file its
//! directory, the protection the private key has. The file backend checks
//! what an operating system lets it check and says what it leaves to the
//! deployment: on Windows, for now, all of it (#3113).
//!
//! Nothing reads this storage on its own: whatever loads a snapshot checks
//! it before anything uses it, and a snapshot that fails those checks
//! refuses the start. It never falls back to other certificates.

use core::fmt;

use crate::prelude::*;
use bacnet_types::error::{Error, Refusal};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::sc_port::ScPortCertificatePems;

/// Who put one part of a stored [`ScPortSnapshot`] there, its certificates
/// or its direct-connect settings, which decides whether the next start
/// runs that part (Decision (lead, 2026-12-16)).
///
/// An [`ScPortPersistence`] keeps both marks with the rest of the record.
/// One that lost them would either keep running certificates the
/// configuration no longer names, or drop those a change activated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScPortOrigin {
    /// The server's start saved what its configuration gave the link, to
    /// prove the storage works. The next start runs its own configuration
    /// and saves that in its place, as if nothing had been stored.
    Configured,
    /// An activation put it there, a peer's or the application's. It wins
    /// over the configuration at every later start, until the storage is
    /// cleared.
    Changed,
}

/// What a BACnet/SC port keeps across a restart, in two parts: the three
/// certificates and the two direct-connect settings, each with whether a
/// change put it there. Public material only.
///
/// It is what the port last ran, but for the certificates of a port that
/// lends its hub: such a port runs those its link was built with, and the
/// record keeps the ones a change put there before the port lent a hub.
///
/// Its `Debug` output gives each certificate's length, not its text.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScPortSnapshot {
    /// Whether an activation or the configuration gave the three
    /// certificates. A change of one of them marks all three: they are
    /// checked and run as one set.
    pub certificates_origin: ScPortOrigin,
    /// The operational certificate, one certificate in PEM.
    pub operational_certificate: Vec<u8>,
    /// The two issuer certificates, each one certificate in PEM; an empty
    /// slot is empty.
    pub issuer_certificates: [Vec<u8>; 2],
    /// Whether an activation or the configuration gave the two
    /// direct-connect settings. A change of one marks both.
    pub settings_origin: ScPortOrigin,
    /// Whether the port initiates direct connections.
    pub direct_initiate: bool,
    /// Whether the port accepts direct connections.
    pub direct_accept: bool,
}

impl ScPortSnapshot {
    /// A snapshot of the operational certificate and two issuer
    /// certificates (an empty slot empty) `certificates_origin` gave, and
    /// the two direct-connect settings `settings_origin` gave.
    pub fn new(
        certificates_origin: ScPortOrigin,
        operational_certificate: Vec<u8>,
        issuer_certificates: [Vec<u8>; 2],
        settings_origin: ScPortOrigin,
        direct_initiate: bool,
        direct_accept: bool,
    ) -> Self {
        Self {
            certificates_origin,
            operational_certificate,
            issuer_certificates,
            settings_origin,
            direct_initiate,
            direct_accept,
        }
    }

    /// The three certificates, as a link is asked about them.
    pub(crate) fn certificates(&self) -> ScPortCertificatePems {
        ScPortCertificatePems::new(
            self.operational_certificate.clone(),
            self.issuer_certificates.clone(),
        )
    }

    /// The record of a port that runs this and keeps `kept`, certificates
    /// a change stored that it does not run: those take the place of the
    /// ones it runs, marked as a change's. Without any, this as it is.
    pub(super) fn keeping(mut self, kept: Option<&ScPortCertificatePems>) -> Self {
        if let Some(kept) = kept {
            self.certificates_origin = ScPortOrigin::Changed;
            self.operational_certificate = kept.operational.clone();
            self.issuer_certificates = kept.issuers.clone();
        }
        self
    }
}

impl fmt::Debug for ScPortSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [first, second] = &self.issuer_certificates;
        f.debug_struct("ScPortSnapshot")
            .field("certificates_origin", &self.certificates_origin)
            .field(
                "operational_certificate_octets",
                &self.operational_certificate.len(),
            )
            .field("issuer_certificate_octets", &[first.len(), second.len()])
            .field("settings_origin", &self.settings_origin)
            .field("direct_initiate", &self.direct_initiate)
            .field("direct_accept", &self.direct_accept)
            .finish()
    }
}

/// Why an [`ScPortPersistence`] did not save a snapshot, which decides
/// whether a server that claims protocol revision 24 starts on it.
///
/// Any [`Error`] is a [`Failed`](Self::Failed), through `?` too, so an
/// implementation names the other case itself and only where it is sure.
#[derive(Debug)]
pub enum ScPortSaveError {
    /// No save here can ever be made durable, whatever is saved and however
    /// often, for this reason: the platform or the medium has no way to. A
    /// server with a BACnet/SC port at revision 24 or later refuses to
    /// start on such storage. The reason is shown to the operator, never to
    /// a peer.
    NeverDurable(Refusal),
    /// This save failed, and another may succeed: a full disk, a directory
    /// with the wrong owner, an I/O error. A server whose start meets it
    /// runs with the port read-only.
    Failed(Error),
}

impl fmt::Display for ScPortSaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NeverDurable(why) => write!(f, "no save here can be made durable: {why}"),
            Self::Failed(error) => error.fmt(f),
        }
    }
}

impl core::error::Error for ScPortSaveError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::NeverDurable(_) => None,
            Self::Failed(error) => Some(error),
        }
    }
}

impl From<Error> for ScPortSaveError {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

#[cfg(feature = "std")]
impl From<std::io::Error> for ScPortSaveError {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error.into())
    }
}

/// What a request the save was made for is refused with: storage the
/// device was given that can't keep its state is a fault of its
/// configuration.
impl From<ScPortSaveError> for Error {
    fn from(error: ScPortSaveError) -> Self {
        match error {
            ScPortSaveError::NeverDurable(why) => Self::InvalidConfig(why),
            ScPortSaveError::Failed(error) => error,
        }
    }
}

/// Application-owned storage for one BACnet/SC port's activated
/// certificates and direct-connect settings.
///
/// A save is called with no database guard held, and must return only once
/// the snapshot is durable: an implementation that cannot make it so
/// returns an error and keeps what it held, and the activation that asked
/// is then refused. An implementation never stores a private key; the
/// snapshot has none to give it.
///
/// A save runs off the request or the start that asked for it, and can
/// outlive it: a start that is dropped while its save runs, or a server
/// that stopped waiting for one, leaves the save going. The next start of
/// the same device may load by then. An implementation never lets a load
/// overtake a save still running: the load waits for it. Otherwise that
/// start would run certificates the save is about to replace.
///
/// What an implementation hands back from a load becomes the port's trust
/// where a change put it there
/// ([`certificates_origin`](ScPortSnapshot::certificates_origin)), so it
/// must be out of reach of anyone the private key is out of reach of. It
/// keeps that mark and the settings' own
/// ([`settings_origin`](ScPortSnapshot::settings_origin)) as they were
/// saved.
pub trait ScPortPersistence: Send + Sync {
    /// What was last saved for `port`, or `None` when nothing was saved.
    fn load(&self, port: ObjectIdentifier) -> Result<Option<ScPortSnapshot>, Error>;

    /// Durably replace what is saved for `port` with `snapshot`. A start
    /// that claims revision 24 calls it before the link first connects, and
    /// again once it has, with what the port runs, or, for a port that
    /// lends its hub, with the certificates a change stored before in place
    /// of those it runs.
    fn save(
        &self,
        port: ObjectIdentifier,
        snapshot: &ScPortSnapshot,
    ) -> Result<(), ScPortSaveError>;
}

#[cfg(feature = "std")]
pub use file::FileScPortPersistence;

#[cfg(feature = "std")]
mod file {
    use std::fs::{self, File};
    use std::io::{self, Read as _, Seek as _};
    use std::path::{Path, PathBuf};

    use std::sync::{Arc, Mutex, MutexGuard};

    use bacnet_types::durable::{self, Durability, Options};
    use bacnet_types::sync::MutexExt as _;

    use super::*;
    use crate::snapshot::sc_port::{self as format, MAX_LEN};

    /// Files holding BACnet/SC ports' activated certificates and
    /// direct-connect settings, one file per port, each replaced whole on
    /// each save. [`new`](Self::new) names the file of the first port that
    /// loads or saves through it; it then refuses any other port, which
    /// needs a file of its own ([`with_port`](Self::with_port)). Two ports
    /// never share a path.
    ///
    /// **One writer per file.** Each file has a lock of its own, held
    /// across each load and save through this value or a clone of it, so
    /// two saves for one port never overlap, and a load waits for a save
    /// still running, one that outlived its start included; another port's
    /// file is not held up by it. Only this value and its clones share the
    /// lock: a process that starts a device again gives the new start the
    /// same one, since a second value made from the same path would not
    /// wait.
    ///
    /// **Protect the file and its directory as you protect the private
    /// key.** Whoever can write either one chooses the device's trust
    /// anchors at its next start.
    ///
    /// - **Saving.** Directories the path needs are created for their
    ///   owner alone (mode 0700 on Unix). The new contents go to a
    ///   temporary file beside the target, created new and, on Unix, with
    ///   mode 0600; it is synchronized and renamed over the target, and the
    ///   directory is synchronized, or on Windows the rename is written
    ///   through to the disk ([`bacnet_types::durable::publish`]). A
    ///   rename replaces a link at the target and never writes through
    ///   one. A failure at any step fails the save. That includes the
    ///   directory sync, and a filesystem that cannot synchronize a
    ///   directory: the new file may then be in place, but a power loss
    ///   could bring the old one back, and with it an issuer that was
    ///   removed. The caller saves the state it serves again, or refuses to
    ///   go on. Of these only a filesystem that cannot synchronize a
    ///   directory is [`ScPortSaveError::NeverDurable`].
    /// - **Loading.** The file is opened as itself, never through a link,
    ///   and must be a regular file within the format's size; anything else
    ///   is an error, not an empty store. Only a path that holds nothing,
    ///   in a directory that passes the checks below or does not exist, is
    ///   `None`.
    /// - **Unix: who can write it.** On Linux, Android, Apple systems and
    ///   the BSDs (FreeBSD, DragonFly, OpenBSD, NetBSD), where this crate
    ///   has the calls for it. A load and a save both refuse a
    ///   directory that its group or others can write to, or that belongs
    ///   to anyone but this process's effective user or root. A load also
    ///   refuses a file that belongs to another user or that its group or
    ///   others can write to. The checks are made on the opened directory
    ///   and on the file opened through it, so what is checked is what is
    ///   read. Directories further up the path are not checked, and
    ///   neither are access control lists: keep both as tight.
    /// - **Any other Unix-like system: every save and every load is
    ///   refused**, before anything is read or written, with an error
    ///   that says to supply your own [`ScPortPersistence`], the save's
    ///   [`ScPortSaveError::NeverDurable`]. There is no
    ///   checked open there, and the backend does not fall back to one
    ///   that checks nothing.
    /// - **Windows: saves are durable, nothing checks who can write.** The
    ///   rename is written through (#3078), so a save that returns survives
    ///   a power loss (on a network share, as far as the share's server
    ///   keeps that promise). A file that another process holds open may
    ///   refuse to be replaced: the save waits about a second for it, then
    ///   fails and leaves the old file. Nothing checks who can write the
    ///   file or its directory: no access control list is read, and a load
    ///   reads whatever file is at the path. Keep that directory to the
    ///   device's own account. The check is tracked as #3113 (Decision
    ///   (maintainer, 2026-12-16): document it now, check in 0.17.0).
    /// - **A platform that is neither Unix nor Windows: every save is
    ///   refused**, before anything is written, as
    ///   [`ScPortSaveError::NeverDurable`]: there is no step there that
    ///   makes a replaced file durable.
    ///
    /// The file holds what [`snapshot::sc_port::encode`] returns; that
    /// module documents the format. It does not coordinate between
    /// processes.
    ///
    /// [`snapshot::sc_port::encode`]: crate::snapshot::sc_port::encode
    #[derive(Clone, Debug)]
    pub struct FileScPortPersistence {
        first: PortFile,
        named: Vec<(ObjectIdentifier, PortFile)>,
    }

    /// One port's file, and its lock: held across each load and save, and
    /// holding the port the file was taken for (for `new`'s file, the
    /// first port that used it; `None` until then).
    #[derive(Clone, Debug)]
    struct PortFile {
        path: PathBuf,
        /// The file as two values naming it are compared: its directory
        /// canonicalized when it exists, then its name.
        key: PathBuf,
        holder: Arc<Mutex<Option<ObjectIdentifier>>>,
    }

    /// Whether a save whose new file is in place counts as durable, given
    /// what the publish said of it: the one place that decides.
    ///
    /// Only a synchronized directory, or on Windows a rename written
    /// through, counts (maintainer decision, 2026-12-12: refuse
    /// everywhere). A filesystem that cannot synchronize a directory does
    /// not, and neither does a platform with no step that makes a name
    /// durable: its rename is not known to survive a power loss. Neither
    /// will change for a later save, so both are
    /// [`ScPortSaveError::NeverDurable`]. A sync that was tried and lost
    /// never gets here: it fails that save alone.
    pub(super) fn durable(sync: Durability) -> Result<(), ScPortSaveError> {
        let why = match sync {
            Durability::DirectorySynced | Durability::WrittenThrough => return Ok(()),
            Durability::NotOnThisPlatform => Refusal::new(
                "a file can't be replaced durably on this platform, which has neither a \
                 directory sync nor a rename written through",
            ),
            Durability::Unsupported(error) => Refusal::text(format!(
                "the file system can't synchronize a directory: {error}"
            )),
        };
        Err(ScPortSaveError::NeverDurable(why))
    }

    impl FileScPortPersistence {
        /// Keep the state of the first port that loads or saves in the file
        /// at `path`. Refuses an empty path and one that names no file.
        pub fn new(path: impl AsRef<Path>) -> Result<Self, Error> {
            Ok(Self {
                first: PortFile::new(path.as_ref())?,
                named: Vec::new(),
            })
        }

        /// Keep `port`'s state in the file at `path`, a file of its own
        /// with its own lock. Refuses a path as [`new`](Self::new) does, a
        /// file this value already names, and a port named before. Two
        /// paths name one file when their directories are one once
        /// canonicalized (links and `.` or `..` resolved) and the names
        /// match; a directory that does not exist yet is compared as
        /// given.
        pub fn with_port(
            mut self,
            port: ObjectIdentifier,
            path: impl AsRef<Path>,
        ) -> Result<Self, Error> {
            let file = PortFile::new(path.as_ref())?;
            let mut files = core::iter::once(&self.first).chain(self.named.iter().map(|(_, f)| f));
            if files.any(|named| named.key == file.key) {
                return Err(file.refused(&file.path, "file is named for another port already"));
            }
            if self.named.iter().any(|(named, _)| *named == port) {
                return Err(Error::InvalidConfig(Refusal::text(format!(
                    "{port}: a BACnet/SC port is given one file"
                ))));
            }
            *file.holder.locked() = Some(port);
            self.named.push((port, file));
            Ok(self)
        }

        /// The file [`new`](Self::new) named.
        pub fn path(&self) -> &Path {
            &self.first.path
        }

        /// The file `port`'s state is kept in: its own, or `new`'s.
        pub fn path_of(&self, port: ObjectIdentifier) -> &Path {
            &self.file(port).path
        }

        fn file(&self, port: ObjectIdentifier) -> &PortFile {
            let named = self.named.iter().find(|(named, _)| *named == port);
            named.map_or(&self.first, |(_, file)| file)
        }

        /// `port`'s file with its lock held, taken for `port`; refused
        /// when another port took it first.
        fn hold(&self, port: ObjectIdentifier) -> Result<Held<'_>, Error> {
            let file = self.file(port);
            let mut holder = file.holder.locked();
            match *holder {
                Some(other) if other != port => Err(file.refused(
                    &file.path,
                    &format!(
                        "file holds {other}'s; give {port} a file of its own \
                         (FileScPortPersistence::with_port)"
                    ),
                )),
                _ => {
                    *holder = Some(port);
                    Ok((file, holder))
                }
            }
        }

        /// Save, making the name durable with `sync` in place of the
        /// publish's own step ([`durable::publish_synced_by`]), with
        /// `port`'s file held: for a test, on every platform.
        #[cfg(test)]
        pub(super) fn save_synced_by(
            &self,
            port: ObjectIdentifier,
            snapshot: &ScPortSnapshot,
            sync: impl FnOnce(&Path) -> io::Result<Durability>,
        ) -> Result<(), ScPortSaveError> {
            let (file, _held) = self.hold(port)?;
            file.save_published_by(port, snapshot, |path, octets, options| {
                durable::publish_synced_by(path, octets, options, sync)
            })
        }
    }

    /// A port's file and its lock, held.
    type Held<'a> = (&'a PortFile, MutexGuard<'a, Option<ObjectIdentifier>>);

    impl PortFile {
        fn new(path: &Path) -> Result<Self, Error> {
            if path.as_os_str().is_empty() {
                return Err(Error::InvalidConfig(Refusal::new(
                    "BACnet/SC port persistence path must not be empty",
                )));
            }
            if path.file_name().is_none() {
                return Err(Error::InvalidConfig(Refusal::new(
                    "BACnet/SC port persistence path must name a file",
                )));
            }
            let key = match (path.parent(), path.file_name()) {
                (Some(parent), Some(name)) => {
                    let parent = if parent.as_os_str().is_empty() {
                        Path::new(".")
                    } else {
                        parent
                    };
                    let canonical = fs::canonicalize(parent).unwrap_or_else(|_| parent.into());
                    canonical.join(name)
                }
                _ => path.to_path_buf(),
            };
            Ok(Self {
                path: path.to_path_buf(),
                key,
                holder: Arc::default(),
            })
        }

        /// The directory the file is in.
        fn directory(&self) -> &Path {
            match self.path.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent,
                _ => Path::new("."),
            }
        }

        fn refused(&self, what: &Path, why: &str) -> Error {
            Error::InvalidConfig(Refusal::text(format!(
                "{}: a BACnet/SC port's stored state {why}",
                what.display()
            )))
        }

        /// Save, putting the file in place with `publish`
        /// ([`durable::publish`], or a test's stand-in); the caller holds
        /// the file's lock.
        ///
        /// The directory check here is advisory: it stops a save into a
        /// directory the next load would refuse, but the publish that
        /// follows goes by path. The check that guards trust is the
        /// load's, made on the handles it reads through.
        fn save_published_by(
            &self,
            port: ObjectIdentifier,
            snapshot: &ScPortSnapshot,
            publish: impl FnOnce(&Path, &[u8], Options) -> Result<Durability, durable::PublishError>,
        ) -> Result<(), ScPortSaveError> {
            let octets = format::encode(port, snapshot).map_err(Error::from)?;
            // Where there is no checked open, no save is ever made.
            #[cfg(unix)]
            unix::checked::available()
                .map_err(|error| ScPortSaveError::NeverDurable(Refusal::text(error.to_string())))?;
            let mut parents = fs::DirBuilder::new();
            parents.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut parents, 0o700);
            parents.create(self.directory())?;
            #[cfg(unix)]
            if self.open_directory()?.is_none() {
                return Err(io::Error::from(io::ErrorKind::NotFound).into());
            }
            let options = Options::replace().owner_only();
            let sync = publish(&self.path, &octets, options)
                .map_err(durable::PublishError::into_io_error)?;
            // In place; whether it is known to survive a power loss.
            durable(sync)
        }

        /// The file opened as itself, or `None` when nothing is there.
        #[cfg(not(unix))]
        fn open(&self) -> Result<Option<File>, Error> {
            let mut options = fs::OpenOptions::new();
            match bacnet_types::host::open_as_itself(options.read(true), &self.path) {
                Ok(file) => Ok(Some(file)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error.into()),
            }
        }
    }

    #[cfg(unix)]
    pub(super) mod unix {
        use std::os::unix::fs::MetadataExt as _;

        use super::*;

        /// The calls the checks are made of, on the systems this crate
        /// takes `nix` for: the ones the transport crate takes it for.
        #[cfg(any(
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        pub(in super::super) mod checked {
            use std::ffi::OsStr;
            use std::fs::File;
            use std::io;
            use std::path::Path;

            use nix::errno::Errno;
            use nix::fcntl::{self, OFlag};
            use nix::sys::stat::Mode;

            /// Whether this system has the calls: it does.
            pub(in super::super::super) fn available() -> io::Result<()> {
                Ok(())
            }

            /// The effective user of this process.
            pub(in super::super) fn user() -> u32 {
                nix::unistd::geteuid().as_raw()
            }

            fn opened<T: Into<File>>(opened: nix::Result<T>) -> io::Result<Option<File>> {
                match opened {
                    Ok(file) => Ok(Some(file.into())),
                    Err(Errno::ENOENT) => Ok(None),
                    Err(error) => Err(error.into()),
                }
            }

            /// The directory at `path`, or `None` when nothing is there.
            pub(in super::super) fn open_directory(path: &Path) -> io::Result<Option<File>> {
                let flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC;
                opened(fcntl::open(path, flags, Mode::empty()))
            }

            /// `name` in `directory`, opened as itself: no link followed,
            /// and no waiting on a FIFO or a terminal put at the name, as
            /// `host::open_as_itself`. `None` when nothing is there.
            pub(in super::super) fn open_in(
                directory: &File,
                name: &OsStr,
            ) -> io::Result<Option<File>> {
                let flags = OFlag::O_RDONLY
                    | OFlag::O_NOFOLLOW
                    | OFlag::O_NONBLOCK
                    | OFlag::O_NOCTTY
                    | OFlag::O_CLOEXEC;
                opened(fcntl::openat(directory, name, flags, Mode::empty()))
            }
        }

        /// The same calls on any other Unix-like system, where this crate
        /// has none of them: each refuses, so a load and a save both fail
        /// closed and nothing falls back to an open that checks nothing.
        #[cfg(not(any(
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "openbsd",
            target_os = "netbsd"
        )))]
        pub(in super::super) mod checked {
            use std::ffi::OsStr;
            use std::fs::File;
            use std::io;
            use std::path::Path;

            /// Whether this system has the calls: it does not.
            pub(in super::super::super) fn available() -> io::Result<()> {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "a BACnet/SC port's stored state cannot be checked on this platform \
                     (no owner and no-follow checks here): supply your own ScPortPersistence",
                ))
            }

            pub(in super::super) fn user() -> u32 {
                u32::MAX
            }

            pub(in super::super) fn open_directory(_: &Path) -> io::Result<Option<File>> {
                available().map(|()| None)
            }

            pub(in super::super) fn open_in(_: &File, _: &OsStr) -> io::Result<Option<File>> {
                available().map(|()| None)
            }
        }

        /// Write permission for the group or for others.
        const OTHERS_WRITE: u32 = 0o022;

        /// Why a directory of this `mode` and `owner` can't hold the
        /// stored state of a process whose effective user is `user`.
        pub(in super::super) fn directory_fault(
            mode: u32,
            owner: u32,
            user: u32,
        ) -> Option<&'static str> {
            if mode & OTHERS_WRITE != 0 {
                Some("must be in a directory only its owner can write to")
            } else if owner != user && owner != 0 {
                Some("must be in a directory of the user the device runs as, or of root")
            } else {
                None
            }
        }

        /// Why a file of this `mode` and `owner` can't be that stored
        /// state.
        pub(in super::super) fn file_fault(
            regular: bool,
            mode: u32,
            owner: u32,
            user: u32,
        ) -> Option<&'static str> {
            if !regular {
                Some("must be a regular file")
            } else if owner != user {
                Some("must belong to the user the device runs as")
            } else if mode & OTHERS_WRITE != 0 {
                Some("must be writable by its owner alone")
            } else {
                None
            }
        }

        impl PortFile {
            /// The file's directory, opened and checked
            /// ([`directory_fault`]). `None` when it is not there.
            pub(super) fn open_directory(&self) -> Result<Option<File>, Error> {
                let path = self.directory();
                let Some(directory) = checked::open_directory(path)? else {
                    return Ok(None);
                };
                let metadata = directory.metadata()?;
                match directory_fault(metadata.mode(), metadata.uid(), checked::user()) {
                    Some(why) => Err(self.refused(path, why)),
                    None => Ok(Some(directory)),
                }
            }

            /// The file, opened as itself through its checked directory,
            /// and checked ([`file_fault`]). `None` when the directory or
            /// the file is not there.
            pub(super) fn open(&self) -> Result<Option<File>, Error> {
                let Some(directory) = self.open_directory()? else {
                    return Ok(None);
                };
                let name = (self.path.file_name())
                    .ok_or_else(|| self.refused(&self.path, "must be a file"))?;
                let Some(file) = checked::open_in(&directory, name)? else {
                    return Ok(None);
                };
                let metadata = file.metadata()?;
                let user = checked::user();
                match file_fault(metadata.is_file(), metadata.mode(), metadata.uid(), user) {
                    Some(why) => Err(self.refused(&self.path, why)),
                    None => Ok(Some(file)),
                }
            }
        }
    }

    impl ScPortPersistence for FileScPortPersistence {
        fn load(&self, port: ObjectIdentifier) -> Result<Option<ScPortSnapshot>, Error> {
            let (at, _held) = self.hold(port)?;
            let Some(file) = at.open()? else {
                return Ok(None);
            };
            if !file.metadata()?.is_file() {
                return Err(at.refused(&at.path, "must be a regular file"));
            }
            // A program started again while the one before it still saves
            // may read just as that save ends, which on Windows still has
            // the file for a moment ([`durable::read_published`]).
            let octets = durable::read_published(|| {
                // Each try reads from the start.
                (&file).seek(io::SeekFrom::Start(0))?;
                let mut octets = Vec::new();
                (&file).take(MAX_LEN as u64 + 1).read_to_end(&mut octets)?;
                Ok(octets)
            })?;
            format::decode(port, &octets)
                .map(Some)
                .map_err(|error| Error::from(error).with_context(&at.path.display().to_string()))
        }

        fn save(
            &self,
            port: ObjectIdentifier,
            snapshot: &ScPortSnapshot,
        ) -> Result<(), ScPortSaveError> {
            // Where nothing makes a name durable, the answer is known before
            // anything is written: a refused save writes nothing.
            #[cfg(not(any(unix, windows)))]
            durable(Durability::NotOnThisPlatform)?;
            let (file, _held) = self.hold(port)?;
            file.save_published_by(port, snapshot, durable::publish)
        }
    }
}

// Not on a Unix-like system with no checked open: there the backend
// refuses every load and save, which `platform_tests` pins.
#[cfg(all(
    test,
    feature = "std",
    any(
        not(unix),
        any(
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "openbsd",
            target_os = "netbsd"
        )
    )
))]
#[path = "sc_persistence_tests.rs"]
mod tests;

#[cfg(all(test, feature = "std", unix))]
mod platform_tests {
    use super::*;
    use bacnet_types::enums::ObjectType;

    /// The file backend checks who can write its file only where this
    /// crate has the calls for it. On any other Unix-like system it
    /// refuses a load and a save alike, says to supply another backend,
    /// and touches nothing.
    #[test]
    fn a_unix_like_system_has_the_checked_open_or_refuses_both_ways() {
        let checked = cfg!(any(
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "openbsd",
            target_os = "netbsd"
        ));
        let available = file::unix::checked::available();
        assert_eq!(available.is_ok(), checked);
        if let Err(error) = available {
            assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
        }
        /// Removes the test's directory when the test ends, a failed
        /// assertion included.
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let name = format!("rb-2852-platform-{}", std::process::id());
        let scratch = Scratch(std::env::temp_dir().join(name));
        let directory = &scratch.0;
        let _ = std::fs::remove_dir_all(directory);
        let store = FileScPortPersistence::new(directory.join("deeper/port")).unwrap();
        let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 3).unwrap();
        let origin = ScPortOrigin::Changed;
        let snapshot = ScPortSnapshot::new(
            origin,
            b"certificate".to_vec(),
            Default::default(),
            origin,
            true,
            true,
        );
        let (saved, loaded) = (store.save(port, &snapshot), store.load(port));
        assert_eq!(saved.is_ok(), checked);
        assert_eq!(loaded.is_ok(), checked);
        if !checked {
            let saved = saved.unwrap_err();
            assert!(matches!(saved, ScPortSaveError::NeverDurable(_)), "{saved}");
            for said in [saved.to_string(), loaded.unwrap_err().to_string()] {
                assert!(said.contains("supply your own ScPortPersistence"), "{said}");
            }
            assert!(!directory.exists(), "a refused save wrote");
        }
    }
}
