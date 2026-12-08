//! Profile I/O at the coordinator boundary, before client construction.

use super::checks::{self, Checks};
use super::{Overrides, Profile, store::Store};
#[cfg(feature = "sc-tls")]
use bacnet_transport::sc::ScKeyPin;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Pure UI requests. Connecting includes the exact document previewed by the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Request {
    List,
    Load(String),
    Save {
        name: String,
        profile: Profile,
        create: bool,
        previous: Option<Profile>,
    },
    Connect {
        name: String,
        profile: Profile,
        attest: bool,
        /// The check warnings the operator confirmed on the preview.
        accepted: Vec<String>,
    },
    /// The key pin of the hub certificate file at this path, for the SC
    /// editor's pins field (#2903). Reads the file and nothing else.
    KeyPin(PathBuf),
}

/// A successful filesystem operation, rendered by the pure UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reply {
    Catalog {
        names: Vec<String>,
        root: String,
    },
    /// The stored profile, and the file checks of its resolved settings.
    Loaded {
        name: String,
        profile: Profile,
        checks: Checks,
    },
    /// A new profile's save failed with its file in place (only the
    /// directory sync failed): the error, and the profile as written, SC
    /// identity included, so a retry from the editor writes the same text
    /// and finds it saved (#2196).
    InPlace {
        error: String,
        profile: Profile,
    },
    /// The key pin of the certificate file a [`Request::KeyPin`] named, and
    /// the subject of the certificate it is the pin of; only a build with
    /// `sc-tls` reads one.
    #[cfg(feature = "sc-tls")]
    KeyPin {
        /// The pin.
        pin: ScKeyPin,
        /// The certificate's subject, escaped and bounded as the
        /// inspection gives it.
        subject: String,
    },
}

/// The key pin of the hub certificate file at `path`, as `bacnet sc-check
/// --sc-cert` computes it (#2903): the pin of the file's first
/// certificate, the hub's own in a chain file. A leading `~/` is the home
/// directory. The file is opened once, without waiting on a FIFO or a
/// terminal, and read only when it is a regular file
/// ([`super::checks::open_regular`]). Without `sc-tls` there is no
/// certificate parser, so it is refused.
pub(crate) fn key_pin(path: &Path) -> Result<Reply, String> {
    #[cfg(feature = "sc-tls")]
    {
        let home = directories::BaseDirs::new();
        let path = home_relative(path, home.as_ref().map(directories::BaseDirs::home_dir));
        let file = super::checks::open_regular(&path)
            .map_err(|why| format!("Hub certificate file {} {why}", path.display()))?;
        crate::sc_check::certificate_pin(file, &path)
            .map(|(pin, subject)| Reply::KeyPin { pin, subject })
    }
    #[cfg(not(feature = "sc-tls"))]
    {
        let _ = path;
        Err("Taking a pin from a certificate file needs a build with sc-tls".into())
    }
}

/// `path` with a leading `~` component read as `home`, as a shell expands
/// it: the editor's path prompt is no shell. Any other path, `~user/…`
/// among them, and any path when no home directory is known, stays as it
/// is.
#[cfg_attr(not(feature = "sc-tls"), allow(dead_code))]
pub(crate) fn home_relative(path: &Path, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_path_buf(),
    }
}

/// What connecting needs: the stored document (as the UI should now show
/// it) and the settings resolved with the command-line overrides.
#[derive(Debug)]
pub(crate) struct Prepared {
    pub(crate) stored: Profile,
    pub(crate) resolved: Profile,
}

/// `p` without what a first connect fills in: the SC identity and the
/// attestation time. Two instances racing that first connect differ only here.
fn first_use_neutral(p: &Profile) -> Profile {
    let mut p = p.clone();
    p.authorized_at_unix = None;
    if let Some(sc) = &mut p.sc {
        (sc.vmac, sc.device_uuid) = (None, None);
    }
    p
}

/// Owns the store and command-line overrides for a profile-enabled session.
pub(crate) struct Service {
    pub(crate) store: Result<Store, String>,
    pub(crate) overrides: Overrides,
}

impl Service {
    pub(crate) fn new(store: Result<Store, String>, overrides: Overrides) -> Self {
        Self { store, overrides }
    }
    fn store(&self) -> Result<&Store, String> {
        self.store.as_ref().map_err(Clone::clone)
    }
    pub(crate) fn catalog(&self) -> Result<Reply, String> {
        let store = self.store()?;
        Ok(Reply::Catalog {
            names: store.list()?,
            root: store.root().display().to_string(),
        })
    }
    /// Read a profile and check its files. Writes nothing.
    pub(crate) fn load(&self, name: &str) -> Result<Reply, String> {
        let profile = self.store()?.load(name)?;
        self.loaded(name, profile)
    }
    fn loaded(&self, name: &str, profile: Profile) -> Result<Reply, String> {
        let checks = checks::inspect(&self.overrides.resolve(&profile)?);
        Ok(Reply::Loaded {
            name: name.into(),
            profile,
            checks,
        })
    }
    /// Save an edited profile. An SC profile gets its VMAC and device UUID
    /// here, once, and relative file paths are made absolute.
    pub(crate) fn save(
        &self,
        name: &str,
        mut profile: Profile,
        create: bool,
        previous: Option<Profile>,
    ) -> Result<Reply, String> {
        let store = self.store()?;
        let stored = if create {
            None
        } else {
            Some(store.load(name)?)
        };
        if let Some(sc) = &mut profile.sc {
            for path in [&mut sc.ca, &mut sc.cert, &mut sc.key] {
                if !path.as_os_str().is_empty() {
                    *path = std::path::absolute(&*path)
                        .map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
                }
            }
            // An identity, once stored, outlives every edit (Annex AB.1.5.3):
            // only a hand edit of the file can change it.
            if let Some(kept) = stored.as_ref().and_then(|p| p.sc.as_ref()) {
                sc.vmac = kept.vmac.or(sc.vmac);
                sc.device_uuid = kept.device_uuid.or(sc.device_uuid);
            }
            sc.assign_identity()?;
        }
        // Changed since it was shown, unless to this very profile: a save
        // whose file went in place but whose directory sync failed is
        // retried as it was.
        if !create && previous != stored && stored.as_ref() != Some(&profile) {
            return Err("profile changed on disk; reload before saving".into());
        }
        self.overrides.resolve(&profile)?;
        if let Err(error) = store.save(name, &profile, create) {
            // The new file went in place: the editor keeps what was
            // written, since a retry that drew a new SC identity would
            // differ from it and be refused.
            if create && store.load(name).is_ok_and(|on_disk| on_disk == profile) {
                return Ok(Reply::InPlace { error, profile });
            }
            return Err(error);
        }
        self.loaded(name, profile)
    }
    /// The workspace of profile `name`, which connecting it created.
    pub(crate) fn workspace(&self, name: &str) -> Option<std::path::PathBuf> {
        self.store.as_ref().ok()?.workspace(name).ok()
    }
    /// Validate the displayed snapshot and its files, persist the SC identity
    /// and the authorization when missing, and prepare the workspace. Any
    /// failure returns before a client exists, so nothing is sent. A check
    /// warning not in `accepted` (fresh, so a file changed since the preview
    /// counts) refuses too.
    pub(crate) fn prepare(
        &self,
        name: &str,
        displayed: &Profile,
        attest: bool,
        accepted: &[String],
    ) -> Result<Prepared, String> {
        let store = self.store()?;
        let mut profile = store.load(name)?;
        if profile != *displayed {
            return Err("profile changed on disk; reload and review it before connecting".into());
        }
        self.overrides.resolve(&profile)?;
        let mut changed = false;
        if let Some(sc) = &mut profile.sc {
            // A hand-written file may lack them; assign before first use.
            changed |= sc.assign_identity()?;
        }
        let resolved = self.overrides.resolve(&profile)?;
        let checks = checks::inspect(&resolved);
        checks.refusal()?;
        checks.unconfirmed(accepted)?;
        if profile.authorized_at_unix.is_none() {
            if !attest {
                return Err("explicit authorization is required before first use".into());
            }
            let at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| format!("cannot timestamp authorization: {e}"))?
                .as_secs();
            profile.authorized_at_unix = Some(at);
            profile.authorized_safety = Some(profile.safety.clone());
            changed = true;
        }
        if changed {
            store.save(name, &profile, false)?;
            // Another instance may have saved its own first identity at the
            // same moment, and the last rename wins: connect as what is on
            // disk, so every instance uses the one identity that persisted.
            let on_disk = store.load(name)?;
            // Only the identity and the attestation time may differ.
            if on_disk.authorized_at_unix.is_none()
                || first_use_neutral(&on_disk) != first_use_neutral(&profile)
            {
                return Err(
                    "profile changed on disk; reload and review it before connecting".into(),
                );
            }
            profile = on_disk;
        }
        store.workspace(name)?;
        let resolved = self.overrides.resolve(&profile)?;
        Ok(Prepared {
            stored: profile,
            resolved,
        })
    }
}
