//! The TUI's write-safety model (#964; `docs/design/tui.md` section 5):
//! the shared core in `bacnet_tool::safety` (levels, tiers, previews, the
//! ledger, the audit log and the workspace lock, #2068), and what only the
//! TUI has:
//!
//! - [`audit`]: the [`Secret`](audit::Secret) a device management password
//!   lives in, and the MS/TP join record, beside the shared log;
//! - [`manage`]: DeviceCommunicationControl and ReinitializeDevice, the
//!   device management requests, always at T3;
//! - the messages between the app and its write worker.
//!
//! The app decides what the user may do; the worker checks the same rules
//! again before it sends anything (through `bacnet_tool::safety::desk`),
//! owns the ledger and the audit log, and records every outcome even when
//! the session ends under a write.

pub(crate) mod audit;
pub(crate) mod manage;
pub(crate) mod revert;

pub(crate) use bacnet_tool::safety::{
    DEFAULT_MINUTES, Effect, Gate, Level, MAX_MINUTES, Occupancy, Outcome, Planned, Preview, Tier,
    WriteSpec, ledger,
};
#[cfg(test)]
pub(crate) use bacnet_tool::safety::{Stored, plan};

use self::ledger::{Entry, OpenError};
use super::profile::Safety;
use bacnet_tool::safety::desk::Sent;

/// Why the session's ledger file can't be used (#2985), kept in parts so
/// the ledger view shows the reason first and the file on a line of its
/// own: however long the path, it never pushes the reason out of view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unusable {
    /// What is wrong: what in it was refused, or why it couldn't be read.
    pub(crate) why: String,
    /// The file.
    pub(crate) path: String,
}

impl From<&OpenError> for Unusable {
    fn from(error: &OpenError) -> Self {
        let why = match error {
            OpenError::Refused { why, .. } => format!("refused: {why}"),
            OpenError::Unreadable { error, .. } => format!("unreadable: {error}"),
            other => other.to_string(),
        };
        Self {
            why,
            path: error.path().display().to_string(),
        }
    }
}

/// A change waiting for its confirmation: a write preview, a device
/// management request, or one device's entries in a revert-all. All go
/// through the one confirmation dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    /// One WriteProperty or a WritePropertyMultiple batch.
    Write(Box<Preview>),
    /// DeviceCommunicationControl or ReinitializeDevice.
    Device(Box<manage::Request>),
    /// One device's entries in a revert-all (#2968).
    Revert(Box<revert::Revert>),
}

impl Change {
    /// The device it goes to, typed out to confirm at T3.
    pub(crate) fn device(&self) -> u32 {
        match self {
            Self::Write(preview) => preview.device,
            Self::Device(request) => request.device,
            Self::Revert(revert) => revert.group.device,
        }
    }

    /// Its tier, or why it is blocked.
    pub(crate) fn gate(&self) -> Gate {
        match self {
            Self::Write(preview) => preview.gate.clone(),
            Self::Device(request) => request.gate(),
            Self::Revert(revert) => revert.gate(),
        }
    }
}

/// Write session requests, UI to worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SafetyCommand {
    /// Arm a write session.
    Arm {
        /// The optional reason or ticket.
        reason: String,
        /// How long, in minutes.
        minutes: u32,
    },
    /// Disarm: by the user, or at expiry.
    Disarm {
        /// The session ran out.
        expired: bool,
    },
    /// The user declined a confirmation, or it closed unanswered; recorded,
    /// nothing sent. A device management request comes without its
    /// password.
    Declined {
        /// What was declined.
        change: Change,
        /// Its session ended while it was open: a reconnect or a disconnect
        /// cleared it (#3022). Recorded with the reason `session-ended`.
        ended: bool,
    },
    /// Read what the writes need and preview them.
    Prepare {
        /// Request id, echoed.
        req: u64,
        /// The writes, all to one device.
        specs: Vec<WriteSpec>,
        /// Send them as one WritePropertyMultiple.
        batch: bool,
        /// The device instance (and network, as `dnet:N`) the command bar
        /// named the device by: it is placed where its device answers as it
        /// before anything is read (#2824), and the writes go there. `None`
        /// for a device named by its address.
        named: Option<(u32, Option<u16>)>,
    },
    /// Send a confirmed preview.
    Execute {
        /// Request id, echoed.
        req: u64,
        /// What was confirmed.
        preview: Box<Preview>,
    },
    /// Send a confirmed device management request.
    Manage {
        /// Request id, echoed.
        req: u64,
        /// What was confirmed, password included.
        request: Box<manage::Request>,
    },
    /// Undo ledger entries, newest first: those confirmed, each as the
    /// ledger held it when confirmed (#2968). One the ledger has changed
    /// since stays.
    Revert {
        /// Request id, echoed.
        req: u64,
        /// The entries confirmed.
        entries: Vec<Entry>,
    },
    /// Leave the ledger's entries in place on exit, and say so in the log.
    Keep,
}

/// Write session reports, worker to UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SafetyEvent {
    /// The session's policy and ledger, once the worker has opened it.
    Ready {
        /// The profile's policy.
        policy: Safety,
        /// A workspace holds a ledger and an audit log; without one
        /// nothing can be armed.
        workspace: bool,
        /// This process's run, which marks the entries it wrote.
        run: String,
        /// The ledger, entries from earlier runs included.
        ledger: Vec<Entry>,
        /// Why the ledger file can't be used, and the file, when it can't
        /// (#2985): it was refused or couldn't be read, so none of its
        /// entries are listed or reverted, and no write is recorded.
        refused: Option<Unusable>,
    },
    /// Armed for this many minutes.
    Armed {
        /// Minutes.
        minutes: u32,
    },
    /// Disarmed.
    Disarmed,
    /// A request was refused, and why.
    Refused {
        /// The request, if it had one.
        req: Option<u64>,
        /// Why.
        reason: String,
    },
    /// A preview to confirm.
    Preview {
        /// The request it answers.
        req: u64,
        /// The preview.
        preview: Box<Preview>,
    },
    /// Writes, or a device management request, ended: each target's result.
    Done {
        /// The request it answers.
        req: u64,
        /// Per write.
        outcomes: Vec<Sent>,
    },
    /// The ledger changed.
    Ledger(Vec<Entry>),
    /// A revert ended with this many entries still outstanding.
    Reverted {
        /// The request it answers.
        req: u64,
        /// Entries that could not be reverted.
        failed: usize,
        /// Each entry confirmed but not reverted, its outcome saying why
        /// (#2988), and each reverted whose outcome the audit log doesn't
        /// hold (#2969).
        left: Vec<Sent>,
    },
}
