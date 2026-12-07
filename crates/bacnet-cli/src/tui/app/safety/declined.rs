//! Confirmations that close unconfirmed are recorded as declined: by the
//! person's own key in the dialog (Esc, Ctrl-C, its lifetime running out),
//! and by anything else that closes one (#3022): a reconnect or a
//! disconnect ending its session, recorded with the reason
//! `session-ended`, and quitting from it, recorded as the person's own
//! decline.
//!
//! One path records them all: the app sends `Declined`, and the write
//! worker that takes it (the ending session's on a disconnect, which takes
//! it before the disconnect; the new session's after a reconnect) records
//! it. An agent's request is its agent's session to record, as on Esc.

use super::super::{App, Overlay};
use super::Modal;
use crate::tui::message::Command;
use crate::tui::safety::{Change, SafetyCommand};

impl App {
    /// Record the person's confirmation on screen, if one is, as declined
    /// before something other than its own keys closes it: `ended` when
    /// its session ended, otherwise as the person's own decline. True when
    /// one was recorded.
    pub(in crate::tui::app) fn decline_shown(
        &mut self,
        ended: bool,
        out: &mut Vec<Command>,
    ) -> bool {
        let Overlay::Safety(modal) = &self.overlay else {
            return false;
        };
        let Modal::Confirm { req, change, .. } = &**modal else {
            return false;
        };
        if self.safety.agents.shows(*req) {
            return false;
        }
        declined(change.clone(), ended, out);
        true
    }
}

/// Record a declined change, a device management request without its
/// password: the password goes no further than the dialog. `ended`: its
/// session ended while it was open.
pub(super) fn declined(mut change: Change, ended: bool, out: &mut Vec<Command>) {
    if let Change::Device(request) = &mut change {
        request.forget_password();
    }
    out.push(Command::Safety(SafetyCommand::Declined { change, ended }));
}
