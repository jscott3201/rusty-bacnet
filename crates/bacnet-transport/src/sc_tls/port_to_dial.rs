//! A BACnet/SC port's TLS configuration with the settings its link will
//! start with, before the first dial (#2852): what the port's owner puts
//! a stored set in force on, and checks a claim of protocol revision 24
//! against, while nothing has connected yet.

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::sc_port::{
    ScPortBeforeDial, ScPortCertificatePems, ScPortChanges, ScPortRefusal, ScPortSettings,
};

use super::{ScNodeTlsConfig, ScPortTls};

/// [`ScPortTls::before_dial`]: the configuration a link will dial through
/// and the settings it will start with.
pub struct ScPortToDial<'a> {
    port: &'a ScPortTls,
    settings: ScPortSettings,
}

impl ScPortTls {
    /// This configuration as a link that will start with `settings` dials
    /// through it, for the port's owner to ask about before the first dial
    /// ([`ScPortBeforeDial`]). A link built by hand says here what it will
    /// be given; its start checks the same against what it runs.
    ///
    /// ```
    /// use bacnet_transport::sc::ScReconnectConfig;
    /// use bacnet_transport::sc_tls::ScPortTls;
    /// use bacnet_types::sc_port::{ScPortBeforeDial, ScPortSettings};
    /// # fn check(port: &ScPortTls) -> Result<(), bacnet_types::sc_port::ScPortRefusal> {
    /// let mut settings = ScPortSettings::default();
    /// settings.device_uuid = [0x42; 16];
    /// ScReconnectConfig::default().describe(&mut settings);
    /// let link = port.before_dial(settings);
    /// link.settings().check_whole_seconds()?;
    /// let _request = link.signing_request()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn before_dial(&self, settings: ScPortSettings) -> ScPortToDial<'_> {
        ScPortToDial {
            port: self,
            settings,
        }
    }
}

impl ScPortBeforeDial for ScPortToDial<'_> {
    fn settings(&self) -> ScPortSettings {
        self.settings.clone()
    }

    fn certificates(&self) -> Result<ScPortCertificatePems, ScPortRefusal> {
        self.port.certificates()
    }

    fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal> {
        port_request(&self.port.config(), self.settings.device_uuid)
    }

    fn restore_stored(
        &self,
        stored: &ScPortChanges,
    ) -> Result<Option<ScPortRefusal>, ScPortRefusal> {
        self.port.restore_stored(stored)
    }
}

/// [`ScNodeTlsConfig::signing_request`] as a port's File holds it, its
/// refusal in the port's words, which name the key's type and nothing of
/// the key.
pub(crate) fn port_request(
    config: &ScNodeTlsConfig,
    device_uuid: [u8; 16],
) -> Result<Vec<u8>, ScPortRefusal> {
    config
        .signing_request(device_uuid)
        .map(String::into_bytes)
        .map_err(|error| {
            ScPortRefusal::unfit(error.to_string())
                .with_property(PropertyIdentifier::CERTIFICATE_SIGNING_REQUEST_FILE)
        })
}

#[cfg(test)]
#[path = "port_to_dial_tests.rs"]
mod tests;
