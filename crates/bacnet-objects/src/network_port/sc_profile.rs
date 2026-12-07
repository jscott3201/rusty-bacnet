//! What a BACnet/SC port declares beyond its link (#2852): the File objects
//! it names for its certificates.
//!
//! Everything else an SC port reports comes from its link, which lends it
//! when the port is published
//! ([`ScPortStatus`](bacnet_types::sc_port::ScPortStatus)), so the two can't
//! disagree. The certificate Files are the device's own objects, so their
//! instances are the declaration's to choose.

use bacnet_types::error::{Error, Refusal};
use bacnet_types::primitives::ObjectIdentifier;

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

/// What a BACnet/SC port declares beyond its link: today, the instances of
/// its certificate Files. See the module docs.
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
}

impl ScPortProfile {
    /// The same profile, naming `files` for the port's certificates.
    pub fn with_certificate_files(mut self, files: ScCertificateFiles) -> Self {
        self.certificate_files = files;
        self
    }

    /// Refuse what [`ScCertificateFiles::check`] refuses.
    pub fn check(&self) -> Result<(), Error> {
        self.certificate_files.check()
    }
}
