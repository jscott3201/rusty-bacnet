//! Standalone-device input validation and shared strict local node TLS policy.

use super::Args;
use super::credentials::{Credentials, required};
use bacnet_transport::sc_tls::ScNodeTlsConfig;

pub(super) struct ScConfig<'a> {
    pub url: &'a str,
    pub vmac: [u8; 6],
    pub uuid: [u8; 16],
    pub tls: ScNodeTlsConfig,
}

impl<'a> ScConfig<'a> {
    pub fn load(args: &'a Args) -> Result<Self, String> {
        // Check every required input and identity before reading any local file.
        let url = required(args.sc_hub.as_deref(), "--sc-hub")?;
        let ca = required(args.sc_ca.as_deref(), "--sc-ca")?;
        let cert = required(args.sc_cert.as_deref(), "--sc-cert")?;
        let key = required(args.sc_key.as_deref(), "--sc-key")?;
        let vmac = hex(required(args.sc_vmac.as_deref(), "--sc-vmac")?, "--sc-vmac")?;
        if vmac == [0; 6] || vmac == [255; 6] {
            return Err("--sc-vmac must not be unknown (all zero) or broadcast (all ff)".into());
        }
        let uuid = hex(
            required(args.sc_device_uuid.as_deref(), "--sc-device-uuid")?,
            "--sc-device-uuid",
        )?;
        if uuid == [0; 16] {
            return Err("--sc-device-uuid must be nonzero and unique on this SC network".into());
        }
        let material = Credentials::load(ca, cert, key, ["--sc-ca", "--sc-cert", "--sc-key"])?;
        let tls = ScNodeTlsConfig::from_pem(&material.ca, &material.chain, &material.key)
            .map_err(|e| material.refused(e))?;
        Ok(Self {
            url,
            vmac,
            uuid,
            tls,
        })
    }
}

fn hex<const N: usize>(text: &str, flag: &str) -> Result<[u8; N], String> {
    // Same input grammar as the standalone device: exactly the digits.
    bacnet_types::hex::decode_array(text).map_err(|_| {
        format!(
            "{flag}: expected {} hexadecimal digits without separators",
            N * 2
        )
    })
}
