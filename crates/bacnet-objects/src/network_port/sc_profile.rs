//! What a BACnet/SC port declares beyond its link (#2852): the File objects
//! it names for its certificates, and the hub function its device runs on
//! it, if any.
//!
//! Everything else an SC port reports comes from its link, which lends it
//! when the port is published
//! ([`ScPortStatus`](bacnet_types::sc_port::ScPortStatus)), so the two can't
//! disagree. The certificate Files are the device's own objects, so their
//! instances are the declaration's to choose. A hub is not part of a
//! link: the application starts it, so the application says which port it
//! belongs to by lending it here ([`ScHubFunction`]).

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use bacnet_types::error::{Error, Refusal};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::sc_port::{ScHubFunctionStatus, uri_fits_row};

use super::sc::MAX_ACCEPT_URIS;

/// The instances of the File objects a BACnet/SC port names for its
/// certificates (Addendum 135-2020cc, Clauses 12.56.Y24 to Y26): the
/// operational certificate, the two issuer certificates and the
/// certificate signing request.
///
/// The server creates these Files when it publishes the port, at claim 24
/// and later only; below 24 the port has no certificate rows and nothing is
/// created, so a File the application keeps at one of these instances
/// stays as it is.
///
/// ```
/// use bacnet_objects::network_port::ScCertificateFiles;
///
/// let files = ScCertificateFiles {
///     operational: 10,
///     ..ScCertificateFiles::DEFAULT
/// };
/// assert!(files.check().is_ok());
/// let shared = ScCertificateFiles {
///     operational: 4_194_300,
///     ..ScCertificateFiles::DEFAULT
/// };
/// assert!(shared.check().is_err()); // one File for two certificates
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScCertificateFiles {
    /// The File holding the port's operational certificate (Y24).
    pub operational: u32,
    /// The Files holding the two issuer certificates (Y25).
    pub issuers: [u32; 2],
    /// The File holding the certificate signing request (Y26).
    pub signing_request: u32,
}

impl ScCertificateFiles {
    /// The instances a port uses unless told others: the top four
    /// addressable File instances, 4194299 to 4194302, out of the way of
    /// the low numbers applications pick.
    pub const DEFAULT: Self = Self {
        operational: ObjectIdentifier::MAX_ADDRESSABLE_INSTANCE - 3,
        issuers: [
            ObjectIdentifier::MAX_ADDRESSABLE_INSTANCE - 2,
            ObjectIdentifier::MAX_ADDRESSABLE_INSTANCE - 1,
        ],
        signing_request: ObjectIdentifier::MAX_ADDRESSABLE_INSTANCE,
    };

    /// The four instances: the operational certificate, the two issuers,
    /// then the signing request.
    pub const fn instances(&self) -> [u32; 4] {
        [
            self.operational,
            self.issuers[0],
            self.issuers[1],
            self.signing_request,
        ]
    }

    /// Refuse an instance that names no addressable File, and two
    /// certificates sharing one File.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] naming the first such instance.
    pub fn check(&self) -> Result<(), Error> {
        let instances = self.instances();
        for (at, instance) in instances.iter().enumerate() {
            if *instance > ObjectIdentifier::MAX_ADDRESSABLE_INSTANCE {
                return Err(Error::InvalidConfig(
                    Refusal::new("certificate File instance {} is not addressable")
                        .with_value(u64::from(*instance)),
                ));
            }
            if instances[..at].contains(instance) {
                return Err(Error::InvalidConfig(
                    Refusal::new(
                        "certificate File instance {} is named for two certificates of one \
                         BACnet/SC port",
                    )
                    .with_value(u64::from(*instance)),
                ));
            }
        }
        Ok(())
    }
}

impl Default for ScCertificateFiles {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The hub function a device runs on its BACnet/SC port, lent to that
/// port's declaration (Addendum 135-2020cc, Table 12-71.8 footnote 2).
///
/// A port with one serves the hub function rows: whether the hub is
/// running, the connections it accepted, the connection requests it
/// refused and the URIs given here. A port without one serves none of
/// them, and is right not to: a hub the device runs apart from this port
/// (or a hub process that is no BACnet device) is not this port's.
///
/// `status` is the hub's own view; a `bacnet_transport::sc_hub::ScHub`
/// gives its with `port_status()`. Lending it shows every reader of the
/// port the address, VMAC and device UUID of each node the hub accepted
/// and of each peer it refused.
///
/// While a hub is lent, the port will refuse changes to its certificates
/// once it takes them (the hub's TLS configuration is the application's,
/// built through the hub's own API); see
/// [`NetworkPortObject::sc_hub_lent`](super::NetworkPortObject::sc_hub_lent).
///
/// ```
/// use std::sync::Arc;
/// use bacnet_objects::network_port::{ScHubFunction, ScPortProfile};
/// use bacnet_types::constructed::{BACnetSCFailedConnectionRequest, BACnetSCHubFunctionConnection};
/// use bacnet_types::sc_port::ScHubFunctionStatus;
///
/// struct Stopped;
/// impl ScHubFunctionStatus for Stopped {
///     fn enabled(&self) -> bool { false }
///     fn connections(&self) -> Vec<BACnetSCHubFunctionConnection> { Vec::new() }
///     fn failed_requests(&self) -> Vec<BACnetSCFailedConnectionRequest> { Vec::new() }
/// }
///
/// let hub = ScHubFunction::new(Arc::new(Stopped)).with_accept_uris(["wss://hub.example:4443"]);
/// let profile = ScPortProfile::default().with_hub_function(hub);
/// assert!(profile.check().is_ok());
/// let odd = ScHubFunction::new(Arc::new(Stopped)).with_accept_uris(["wss://user:secret@hub"]);
/// assert!(ScPortProfile::default().with_hub_function(odd).check().is_err());
/// ```
#[derive(Clone)]
pub struct ScHubFunction {
    status: Arc<dyn ScHubFunctionStatus>,
    accept_uris: Vec<String>,
}

impl ScHubFunction {
    /// The hub function whose view is `status`, with no accept URI.
    pub fn new(status: Arc<dyn ScHubFunctionStatus>) -> Self {
        Self {
            status,
            accept_uris: Vec::new(),
        }
    }

    /// The same hub function, with `uris` as the WebSocket URIs a node may
    /// reach it by, which SC_Hub_Function_Accept_URIs shows (Clause
    /// 12.56.Y15). They are for a reader's information: they configure
    /// nothing, and the hub listens where the application bound it. Each
    /// is served as given, query string and all, to every reader of the
    /// object, so none may hold a token or any other secret.
    /// [`ScPortProfile::check`] refuses more than 16, and one a row can't
    /// show ([`uri_fits_row`]).
    pub fn with_accept_uris(mut self, uris: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.accept_uris = uris.into_iter().map(Into::into).collect();
        self
    }

    /// The URIs [`with_accept_uris`](Self::with_accept_uris) gave.
    pub fn accept_uris(&self) -> &[String] {
        &self.accept_uris
    }

    /// The hub's view.
    pub fn status(&self) -> &Arc<dyn ScHubFunctionStatus> {
        &self.status
    }

    fn check(&self) -> Result<(), Error> {
        if self.accept_uris.len() > MAX_ACCEPT_URIS {
            return Err(Error::invalid_config(
                "a BACnet/SC port shows at most 16 hub function accept URIs",
            ));
        }
        if !self.accept_uris.iter().all(|uri| uri_fits_row(uri)) {
            return Err(Error::invalid_config(
                "a hub function accept URI must be at most 256 octets of printable ASCII \
                 with no user information (no '@')",
            ));
        }
        Ok(())
    }
}

impl fmt::Debug for ScHubFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScHubFunction")
            .field("accept_uris", &self.accept_uris)
            .finish_non_exhaustive()
    }
}

/// Two are equal when they lend the same hub and give the same URIs.
impl PartialEq for ScHubFunction {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::addr_eq(Arc::as_ptr(&self.status), Arc::as_ptr(&other.status))
            && self.accept_uris == other.accept_uris
    }
}

impl Eq for ScHubFunction {}

/// What a BACnet/SC port declares beyond its link: the instances of its
/// certificate Files, and the hub function its device runs on it. See the
/// module docs.
///
/// ```
/// use bacnet_objects::network_port::{ScCertificateFiles, ScPortProfile};
///
/// let profile = ScPortProfile::default().with_certificate_files(ScCertificateFiles {
///     operational: 20,
///     issuers: [21, 22],
///     signing_request: 23,
/// });
/// assert_eq!(profile.certificate_files.operational, 20);
/// ```
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScPortProfile {
    /// The File instances the port names for its certificates.
    pub certificate_files: ScCertificateFiles,
    /// The hub function the device runs on this port; `None` for a port
    /// that hosts no hub.
    pub hub_function: Option<ScHubFunction>,
}

impl ScPortProfile {
    /// The same profile, naming `files` for the port's certificates.
    pub fn with_certificate_files(mut self, files: ScCertificateFiles) -> Self {
        self.certificate_files = files;
        self
    }

    /// The same profile, with `hub` as the hub function the device runs on
    /// this port.
    pub fn with_hub_function(mut self, hub: ScHubFunction) -> Self {
        self.hub_function = Some(hub);
        self
    }

    /// Whether the port lends a hub: it hosts a hub function. Such a port
    /// runs the certificates its link was built with, the hub's TLS
    /// configuration being the application's (design note §6.6).
    pub fn lends_hub(&self) -> bool {
        self.hub_function.is_some()
    }

    /// Refuse what [`ScCertificateFiles::check`] refuses, and a hub
    /// function with more accept URIs than a row shows or one a row can't
    /// show ([`ScHubFunction::with_accept_uris`]).
    pub fn check(&self) -> Result<(), Error> {
        self.certificate_files.check()?;
        match &self.hub_function {
            Some(hub) => hub.check(),
            None => Ok(()),
        }
    }
}
