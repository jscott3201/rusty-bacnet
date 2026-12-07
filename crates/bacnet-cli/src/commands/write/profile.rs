//! The profile a one-shot `write` or `writem` runs on (#2979), loaded and
//! checked before anything is sent: its transport sends the writes, its
//! write policy says whether they may go and at what danger, and its
//! workspace keeps the ledger and the audit log, so the TUI on the same
//! profile lists and reverts them.

use std::path::PathBuf;

use bacnet_tool::class::Class;

use crate::args::{Cli, Command};
use crate::core::guard::{Reason, Refusal};
use crate::transport::TransportArgs;
use crate::tui::profile::Writes;
use crate::tui::profile::overrides::has_transport_flags;
use crate::tui::profile::store::Store;

/// Where a one-shot write is recorded, and what its profile allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Workspace {
    /// The profile's name.
    pub(crate) name: String,
    /// Its workspace: the ledger, the audit log and their lock.
    pub(crate) dir: PathBuf,
    /// Its write policy allows dangerous operations (priority 6).
    pub(crate) dangerous: bool,
    /// `BIP`, `BIP6`, `SC` or `MSTP`, for the audit records.
    pub(crate) transport: &'static str,
    /// The local end of its link, for the audit records.
    pub(crate) local: String,
}

/// A loaded profile: its workspace, and the transport the writes go by.
#[derive(Clone)]
pub(crate) struct WriteProfile {
    /// Where the writes are recorded.
    pub(crate) workspace: Workspace,
    /// The profile's transport, used in place of the command line's.
    pub(crate) args: TransportArgs,
}

/// The transport settings may hold credentials, so only the workspace is
/// shown.
impl std::fmt::Debug for WriteProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteProfile")
            .field("workspace", &self.workspace)
            .finish_non_exhaustive()
    }
}

/// Load the profile a `write` or `writem` names into `cli`, from the store
/// `store` opens; any other command is left alone. Refused, with nothing
/// sent, without `--profile`, beside transport flags, for a profile that
/// can't be loaded, one the TUI never authorized (or whose write policy
/// was raised since), or one whose policy is `writes = "never"`.
pub(crate) fn load(
    cli: &mut Cli,
    store: impl FnOnce() -> Result<Store, String>,
) -> Result<(), Refusal> {
    let (command, name) = match &cli.command {
        Some(Command::Write { profile, .. }) => ("write", profile.clone()),
        Some(Command::Writem { profile, .. }) => ("writem", profile.clone()),
        _ => return Ok(()),
    };
    let refuse = |reason, missing: Vec<&'static str>, why: String| {
        let message = format!("{command}: {why}; nothing was sent");
        Err(Refusal::because(
            reason,
            command,
            Some(Class::Write),
            missing,
            message,
        ))
    };
    let Some(name) = name else {
        return refuse(
            Reason::ProfileRequired,
            vec!["--profile"],
            "a write needs --profile NAME: the profile's workspace keeps the ledger and the audit \
             log that record it, so the TUI on that profile lists and reverts it, and the \
             profile's transport sends it"
                .into(),
        );
    };
    if has_transport_flags(cli) {
        return refuse(
            Reason::TransportFlags,
            vec![],
            format!(
                "transport flags can't change profile {name}'s transport; edit the profile in \
                 `bacnet tui`, or leave the flags out"
            ),
        );
    }
    let loaded = store().and_then(|store| {
        if !store.exists(&name)? {
            return Err(format!(
                "no profile named {name} in {}: create it in `bacnet tui`",
                store.root().join("profiles").display()
            ));
        }
        Ok((store.load(&name)?, store))
    });
    let (profile, store) = match loaded {
        Ok(loaded) => loaded,
        Err(why) => return refuse(Reason::ProfileUnusable, vec![], why),
    };
    // A load drops an authorization that doesn't cover the policy now.
    if profile.authorized_at_unix.is_none() {
        return refuse(
            Reason::ProfileNotAuthorized,
            vec![],
            format!(
                "profile {name} is not authorized (or its write policy was raised since): \
                 connect to it in `bacnet tui` and attest its authorization first"
            ),
        );
    }
    if profile.safety.writes == Writes::Never {
        return refuse(
            Reason::WritesNever,
            vec![],
            format!("profile {name} sets writes = \"never\""),
        );
    }
    let opened = store
        .workspace(&name)
        .and_then(|dir| Ok((dir, profile.transport_args()?)));
    let (dir, args) = match opened {
        Ok(opened) => opened,
        Err(why) => {
            return refuse(
                Reason::ProfileUnusable,
                vec![],
                format!("profile {name}: {why}"),
            );
        }
    };
    let (transport, local) = crate::core::writer::local(&args);
    let workspace = Workspace {
        name,
        dir,
        dangerous: profile.safety.dangerous,
        transport,
        local,
    };
    cli.write_profile = Some(Box::new(WriteProfile { workspace, args }));
    Ok(())
}

#[cfg(test)]
#[path = "profile_tests.rs"]
mod tests;
