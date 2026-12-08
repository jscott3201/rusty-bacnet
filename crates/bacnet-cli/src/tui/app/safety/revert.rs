//! Revert-all from the ledger (`R`) and the exit guard (`r`) at the tier of
//! what it sends (#2968; [`crate::tui::safety::revert`]): a person's own
//! T1 entries on the ledger's light `y`, anything else in an armed session
//! with one confirmation per device, through the confirmation dialog.

use super::super::{App, Link};
use super::pages::Dialog;
use super::{Modal, ModalKey};
use crate::tui::message::Command;
use crate::tui::safety::ledger::Entry;
use crate::tui::safety::revert::{Revert, Step};
use crate::tui::safety::{Change, SafetyCommand};

/// Why a revert-all that needs a confirmation per device isn't started.
pub(crate) const REVERT_ARM_HINT: &str = "Reverting an agent's change, or one above T1, is a \
     write: press W to arm a write session, then revert again; each device's changes are \
     confirmed at their tier.";

impl App {
    /// A key in the ledger: `R` asks to revert all (the light `y`, or the
    /// first device's confirmation), `y` answers the light one, once each
    /// of its pages has been shown (#3021).
    pub(super) fn ledger_key(
        &mut self,
        key: ModalKey,
        (notice, confirm): (Option<String>, bool),
        out: &mut Vec<Command>,
    ) -> Option<Modal> {
        let light = Dialog::Light(self.safety.light);
        match key {
            ModalKey::Char('R') if !self.safety.ledger.is_empty() => self.ask_revert(notice, out),
            ModalKey::PageDown | ModalKey::PageUp if confirm => {
                self.safety.pages.turn(key == ModalKey::PageDown);
                Some(Modal::Ledger { notice, confirm })
            }
            ModalKey::Char('y') if confirm && !self.safety.pages.confirmable(light) => {
                Some(Modal::Ledger { notice, confirm })
            }
            ModalKey::Char('y') if confirm => self.revert_all(out),
            // Back to the exit guard when it asked.
            ModalKey::Esc | ModalKey::Char('q') if confirm => self.after_declined(),
            ModalKey::Esc | ModalKey::Char('q') => None,
            _ => Some(Modal::Ledger { notice, confirm }),
        }
    }

    /// Ask to revert all: the light `y`'s paged dialog when every entry is
    /// light, so it sends only what was shown, else the first device's
    /// confirmation.
    fn ask_revert(&mut self, notice: Option<String>, out: &mut Vec<Command>) -> Option<Modal> {
        match Revert::of(&self.safety.ledger) {
            Step::Send(_) => {
                self.safety.light += 1;
                Some(Modal::Ledger {
                    notice,
                    confirm: true,
                })
            }
            Step::Confirm(_) => self.revert_all(out),
        }
    }

    /// A key in the exit guard: `r` reverts all and quits, through the
    /// same dialogs as `R`.
    pub(super) fn exit_guard_key(
        &mut self,
        key: ModalKey,
        error: Option<String>,
        out: &mut Vec<Command>,
    ) -> Option<Modal> {
        match key {
            ModalKey::Char('r') if !matches!(self.link, Link::Up { .. }) => Some(Modal::ExitGuard(
                Some("Not connected: reverting needs the network.".into()),
            )),
            ModalKey::Char('r') => {
                self.safety.quitting = true;
                self.ask_revert(None, out)
            }
            ModalKey::Char('k') => {
                out.push(Command::Safety(SafetyCommand::Keep));
                self.quit = true;
                None
            }
            ModalKey::Esc | ModalKey::Char('c') => None,
            _ => Some(Modal::ExitGuard(error)),
        }
    }

    /// Revert every entry: at once when each is light (the light `y`, once
    /// its dialog has been shown whole), else the first device's
    /// confirmation, in an armed session only.
    fn revert_all(&mut self, out: &mut Vec<Command>) -> Option<Modal> {
        match Revert::of(&self.safety.ledger) {
            Step::Send(entries) => self.revert(entries, out),
            Step::Confirm(_) if self.safety.armed.is_none() => {
                let why = Some(REVERT_ARM_HINT.to_string());
                Some(match std::mem::take(&mut self.safety.quitting) {
                    true => Modal::ExitGuard(why),
                    false => Modal::Ledger {
                        notice: why,
                        confirm: false,
                    },
                })
            }
            Step::Confirm(revert) => Some(self.confirm_revert(revert)),
        }
    }

    /// The dialog for `revert`'s group, with a request of its own, so its
    /// key guard starts again.
    fn confirm_revert(&mut self, revert: Box<Revert>) -> Modal {
        Modal::Confirm {
            req: self.safety_req(),
            change: Change::Revert(revert),
            typed: String::new(),
            error: None,
            opened: self.now,
        }
    }

    /// A device's group confirmed: the next one's dialog, or the revert of
    /// every entry confirmed.
    pub(super) fn group_confirmed(
        &mut self,
        revert: Revert,
        out: &mut Vec<Command>,
    ) -> Option<Modal> {
        match revert.next() {
            Step::Confirm(next) => Some(self.confirm_revert(next)),
            Step::Send(entries) => self.revert(entries, out),
        }
    }

    /// Where a declined or unsent confirmation leaves the screen: back at
    /// the exit guard when it was a revert on the way out, else closed.
    pub(super) fn after_declined(&mut self) -> Option<Modal> {
        std::mem::take(&mut self.safety.quitting).then_some(Modal::ExitGuard(None))
    }

    fn revert(&mut self, entries: Vec<Entry>, out: &mut Vec<Command>) -> Option<Modal> {
        if !self.may_transmit() {
            self.safety.quitting = false;
            return None;
        }
        let req = self.safety_req();
        self.safety.pending = Some(req);
        out.push(Command::Safety(SafetyCommand::Revert { req, entries }));
        Some(Modal::Waiting {
            req,
            what: "Reverting, newest first...",
        })
    }
}
