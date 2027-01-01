//! The confirmation dialog's keys, at its tier: Esc declines; once its key
//! guard has passed, Enter (T1), `y` (T2) or the device instance typed
//! (T3) confirms. The dialog pages (PgDn, PgUp) and confirms only once
//! every entry it sends has been shown (#3021, #3050): a write's items, an
//! attached agent's batch included, as well as a revert's.

use std::time::Instant;

use super::super::App;
use super::super::agents::AgentAnswer;
use super::pages::Dialog;
use super::{FLASH_FOR, Modal, ModalKey, declined};
use crate::tui::message::Command;
use crate::tui::safety::{Change, Gate, SafetyCommand, Tier};

impl App {
    pub(super) fn confirm_key(
        &mut self,
        key: ModalKey,
        req: u64,
        change: Change,
        (mut typed, error, opened): (String, Option<String>, Instant),
        out: &mut Vec<Command>,
    ) -> Option<Modal> {
        let fresh = self.too_soon(Dialog::Confirm(req));
        let device = change.device();
        let confirmed = match (&change.gate(), key) {
            (_, ModalKey::Esc) => {
                if self.agent_answer(req, AgentAnswer::Declined) {
                    return None;
                }
                declined(change, false, out);
                self.flash("Declined: nothing was sent.", FLASH_FOR);
                return self.after_declined();
            }
            (_, ModalKey::PageDown | ModalKey::PageUp) => {
                self.safety.pages.turn(key == ModalKey::PageDown);
                false
            }
            // Too soon after it was first drawn to have been read: every
            // key but Esc is dropped, so nothing typed ahead counts.
            _ if fresh => false,
            (Gate::Allowed(Tier::T1), ModalKey::Enter) => true,
            (Gate::Allowed(Tier::T2), ModalKey::Char('y')) => true,
            (Gate::Allowed(Tier::T3), ModalKey::Char(ch)) if ch.is_ascii_digit() => {
                typed.push(ch);
                false
            }
            (Gate::Allowed(Tier::T3), ModalKey::Backspace) => {
                typed.pop();
                false
            }
            (Gate::Allowed(Tier::T3), ModalKey::Enter) => {
                if typed == device.to_string() {
                    true
                } else {
                    let error = format!("Type the device instance, {device}, to confirm.");
                    return Some(Modal::Confirm {
                        req,
                        change,
                        typed: String::new(),
                        error: Some(error),
                        opened,
                    });
                }
            }
            _ => false,
        };
        // It confirms only what was shown: every page of it, drawn whole
        // (#3021, #3050).
        if !confirmed || !self.safety.pages.confirmable(Dialog::Confirm(req)) {
            return Some(Modal::Confirm {
                req,
                change,
                typed,
                error,
                opened,
            });
        }
        if self.safety.armed.is_none() {
            if self.agent_answer(req, AgentAnswer::NotArmed) {
                return None;
            }
            self.flash(
                "The write session has expired; nothing was sent.",
                FLASH_FOR,
            );
            declined(change, false, out);
            return self.after_declined();
        }
        // An agent's write goes back to its session, which sends it.
        if self.agent_answer(req, AgentAnswer::Confirmed) {
            return None;
        }
        let (command, what) = match change {
            Change::Write(preview) => (SafetyCommand::Execute { req, preview }, "Writing..."),
            Change::Device(request) => (SafetyCommand::Manage { req, request }, "Sending..."),
            Change::Revert(revert) => return self.group_confirmed(*revert, out),
        };
        self.safety.pending = Some(req);
        out.push(Command::Safety(command));
        Some(Modal::Waiting { req, what })
    }
}
