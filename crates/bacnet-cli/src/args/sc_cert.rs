//! The arguments of `bacnet sc-cert` (#2852), out of `args.rs` for its size
//! cap: a BACnet/SC port's certificates staged, validated and activated,
//! each step its own command.

use std::path::PathBuf;

use bacnet_ops::sc_port::CertificateSlot;
use clap::{Args, Subcommand};

use super::password::PasswordArgs;

/// One step of `bacnet sc-cert`.
#[derive(Debug, Subcommand)]
pub(crate) enum ScCertStep {
    /// Put a certificate in one of a BACnet/SC port's certificate Files:
    /// the File is emptied, then written whole. The device keeps it
    /// pending until an activation.
    Stage {
        #[command(flatten)]
        at: ScCertAt,
        /// The port's Network Port instance.
        #[arg(value_name = "PORT")]
        network_port: u32,
        /// The File: operational, issuer-1 or issuer-2.
        slot: CertificateSlot,
        /// A PEM file holding one certificate: not a CA for operational,
        /// a CA for issuer-1 and issuer-2. Anything else is refused before
        /// a request is sent.
        pem: PathBuf,
    },
    /// Ask the device to check the port's pending changes, and print its
    /// verdict.
    Validate {
        #[command(flatten)]
        at: ScCertAt,
        /// The port's Network Port instance.
        #[arg(value_name = "PORT")]
        network_port: u32,
    },
    /// Reinitialize the device with ACTIVATE_CHANGES: every port's pending
    /// changes take effect, and its BACnet/SC connections start again
    /// under them. It can't be undone from here.
    ///
    /// The port's Changes_Pending is read first: with nothing pending
    /// nothing is sent. The device's password goes with --password and no
    /// value, read from BACNET_PASSWORD or typed at a prompt that doesn't
    /// echo it; --password-stdin is refused, as the step reads the device
    /// instance from the terminal.
    Activate {
        #[command(flatten)]
        at: ScCertAt,
        /// The port's Network Port instance.
        #[arg(value_name = "PORT")]
        network_port: u32,
        #[command(flatten)]
        password: PasswordArgs,
    },
}

/// The profile and the device every step names.
#[derive(Debug, Args)]
pub(crate) struct ScCertAt {
    /// The profile whose transport and workspace (its audit log) the step
    /// uses; transport flags are refused with it.
    #[arg(long, value_name = "NAME")]
    pub(crate) profile: Option<String>,
    /// Target device.
    pub(crate) target: String,
}

// Read by the step's run, which needs the profiles of the `tui` feature;
// without it the write guard refuses the command first.
#[cfg(feature = "tui")]
impl ScCertStep {
    /// The profile and the device the step names.
    pub(crate) fn at(&self) -> &ScCertAt {
        match self {
            Self::Stage { at, .. } | Self::Validate { at, .. } | Self::Activate { at, .. } => at,
        }
    }

    /// The Network Port instance the step names.
    pub(crate) fn port(&self) -> u32 {
        match self {
            Self::Stage { network_port, .. }
            | Self::Validate { network_port, .. }
            | Self::Activate { network_port, .. } => *network_port,
        }
    }

    /// The step's name, in its audit records.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Stage { .. } => "stage",
            Self::Validate { .. } => "validate",
            Self::Activate { .. } => "activate",
        }
    }
}
