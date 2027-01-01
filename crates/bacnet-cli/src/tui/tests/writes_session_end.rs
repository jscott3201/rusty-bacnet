//! A confirmation that something other than its own keys closes is still
//! recorded as declined (#3022): a disconnect or a new session, which end
//! the session it was for, with the reason `session-ended`; a quit
//! between two Ctrl-Cs as the person's own decline. On a disconnect the
//! ending session's write worker takes it, ahead of the disconnect; after
//! a reconnect the new session's does. An agent's request is its agent's
//! session to record. The app alone, then against the lab on paused time.

use std::path::Path;
use std::time::Duration;

use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use serde_json::{Value, json};

use super::site::{ClientLimits, Server, Site};
use super::writes::{LAB, arm, audit, lab, modal, options, write};
use super::writes_ledger::{earlier, leave_ledger};
use super::*;
use crate::tui::app::Overlay;
use crate::tui::app::safety::{CONFIRM_GUARD, Modal};
use crate::tui::profile::Safety;
use crate::tui::safety::audit::Secret;
use crate::tui::safety::ledger::{Entry, State};
use crate::tui::safety::manage::{Action as Manage, DccTime, Request};
use crate::tui::safety::revert::{Group, Revert};
use crate::tui::safety::{Change, Gate, Preview, SafetyCommand, SafetyEvent, Tier};
use crate::tui::worker::write::SESSION_ENDED;

/// An armed, connected app whose ledger holds `ledger`.
fn armed(ledger: Vec<Entry>) -> App {
    let mut app = connected_app();
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Ready {
            policy: Safety::default(),
            workspace: true,
            run: "this-run".into(),
            ledger,
            refused: None,
        }),
    );
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Armed { minutes: 15 }),
    );
    app
}

/// AO:1 at priority 8 by this run: a T2 revert, so a confirmation.
fn heavy() -> Entry {
    Entry {
        run: "this-run".into(),
        ..earlier(State::Applied)
    }
}

fn preview() -> Change {
    Change::Write(Box::new(Preview {
        address: bacnet_ops::DeviceAddress::local(&super::writes::LAB_MAC).unwrap(),
        device: LAB,
        items: Vec::new(),
        batch: false,
        reverts: false,
        gate: Gate::Allowed(Tier::T1),
        why: None,
    }))
}

fn revert() -> Change {
    Change::Revert(Box::new(Revert {
        group: Group {
            device: LAB,
            address: heavy().address,
            entries: vec![heavy()],
            tier: (Tier::T2, None),
        },
        rest: Vec::new(),
        confirmed: Vec::new(),
    }))
}

/// A DeviceCommunicationControl with a password typed.
fn dcc(password: Option<Secret>) -> Change {
    Change::Device(Box::new(Request {
        device: LAB,
        at: bacnet_ops::DeviceAddress::local(&super::writes::LAB_MAC).unwrap(),
        action: Manage::Dcc {
            state: bacnet_types::enums::EnableDisable::DISABLE_INITIATION,
            time: DccTime::Default,
        },
        password,
    }))
}

/// `change` on screen, to confirm.
fn showing(app: &mut App, change: Change) {
    let opened = app.now;
    app.overlay = Overlay::Safety(Box::new(Modal::Confirm {
        req: 1,
        change,
        typed: String::new(),
        error: None,
        opened,
    }));
}

/// The decline of `change` its session's end records.
fn ended(change: Change) -> Command {
    Command::Safety(SafetyCommand::Declined {
        change,
        ended: true,
    })
}

/// A new session clears a write preview, a revert-all's confirmation and
/// a device management request, each recorded as declined because its
/// session ended; the request without its password.
#[test]
fn a_new_session_declines_the_confirmation_it_clears() {
    for (change, recorded) in [
        (preview(), preview()),
        (revert(), revert()),
        (dcc(Some(Secret::new("s3cret"))), dcc(None)),
    ] {
        let mut app = armed(vec![heavy()]);
        showing(&mut app, change);
        let generation = app.generation + 1;
        let commands = worker(&mut app, WorkerEvent::SessionStarted { generation });
        assert_eq!(commands, [ended(recorded)]);
        assert_eq!(app.overlay, Overlay::None);
    }
}

/// A disconnect declines it first, so the ending session's write worker
/// takes the decline before the disconnect.
#[test]
fn a_disconnect_declines_it_ahead_of_the_disconnect() {
    let mut app = armed(Vec::new());
    showing(&mut app, preview());
    let commands = act(&mut app, Action::Disconnect);
    assert_eq!(commands, [ended(preview()), Command::Disconnect]);
    assert_eq!(app.overlay, Overlay::None);
    // Nothing on screen: nothing declined.
    let generation = app.generation + 1;
    assert!(worker(&mut app, WorkerEvent::SessionStarted { generation }).is_empty());
}

fn ctrl_c(app: &mut App) -> Vec<Command> {
    press_with(app, KeyCode::Char('c'), KeyModifiers::CONTROL)
}

/// A confirmation opened between two Ctrl-Cs is declined as the person's
/// own on the second: the exit guard follows while changes are in effect,
/// and the TUI quits when none are.
#[test]
fn a_quit_between_two_ctrl_cs_declines_it() {
    let declined = |change| {
        Command::Safety(SafetyCommand::Declined {
            change,
            ended: false,
        })
    };
    let mut app = armed(vec![heavy()]);
    assert!(ctrl_c(&mut app).is_empty());
    showing(&mut app, revert());
    assert_eq!(ctrl_c(&mut app), [declined(revert())]);
    assert!(matches!(modal(&app), Some(Modal::ExitGuard(None))));
    assert!(!app.quit);

    let mut app = armed(Vec::new());
    assert!(ctrl_c(&mut app).is_empty());
    showing(&mut app, preview());
    assert_eq!(ctrl_c(&mut app), [declined(preview())]);
    assert!(app.quit);
    // Closed with it, so the loop's end has nothing left to decline.
    assert_eq!(app.overlay, Overlay::None);
    assert!(!app.decline_shown(false, &mut Vec::new()));
}

/// While a write is out, its change isn't in the ledger yet: the exit
/// guard's `r` (and the ledger's `R`) wait for its answer, saying so,
/// rather than revert without it and quit; once it is answered, `r`
/// reverts with it.
#[test]
fn a_write_out_holds_the_guards_revert() {
    use crate::tui::app::safety::revert::REVERT_WAIT_HINT;
    let waits = |app: &App| match modal(app) {
        Some(Modal::ExitGuard(Some(why))) => why == REVERT_WAIT_HINT,
        Some(Modal::Ledger {
            notice: Some(why),
            confirm: false,
        }) => why == REVERT_WAIT_HINT,
        _ => false,
    };
    let mut app = armed(Vec::new());
    showing(&mut app, preview());
    advance(&mut app, CONFIRM_GUARD);
    let [Command::Safety(SafetyCommand::Execute { req, .. })] =
        &press(&mut app, KeyCode::Enter)[..]
    else {
        panic!("the write");
    };
    let req = *req;
    for _ in 0..2 {
        ctrl_c(&mut app);
    }
    assert!(matches!(modal(&app), Some(Modal::ExitGuard(None))));
    assert!(press(&mut app, KeyCode::Char('r')).is_empty());
    assert!(waits(&app), "{:?}", app.overlay);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('u'));
    // The ledger lists nothing yet; `R` waits as well once it holds some.
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Ledger(vec![heavy()])),
    );
    assert!(press(&mut app, KeyCode::Char('R')).is_empty());
    assert!(waits(&app), "{:?}", app.overlay);
    assert!(!app.quit);
    let outcomes = Vec::new();
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Done { req, outcomes }),
    );
    press(&mut app, KeyCode::Esc);
    for _ in 0..2 {
        ctrl_c(&mut app);
    }
    press(&mut app, KeyCode::Char('r'));
    assert!(
        matches!(modal(&app), Some(Modal::Confirm { .. })),
        "{:?}",
        app.overlay
    );
}

/// The UI loop ending with a confirmation open, other than by a key (its
/// input ending or failing, the worker stopping), declines it on the way
/// out, once; a quit by key has already closed it, so declines it once
/// too. A failing read ends the loop with its error, after the decline.
#[tokio::test(start_paused = true)]
async fn the_loop_ending_declines_what_is_open() {
    use super::event_loop::{harness, run_app};
    use crate::tui::event_loop::run;
    let declines = |commands: &mut tokio::sync::mpsc::Receiver<Command>| {
        let mut found = Vec::new();
        while let Ok(command) = commands.try_recv() {
            if let Command::Safety(SafetyCommand::Declined { ended, .. }) = command {
                found.push(ended);
            }
        }
        found
    };
    for ending in ["input", "worker", "keys", "error"] {
        let mut h = harness();
        let mut app = armed(Vec::new());
        showing(&mut app, preview());
        match ending {
            "input" => drop(h.keys),
            "worker" => drop(h.events),
            "error" => {
                let gone = std::io::Error::other("the terminal went away");
                h.io.input = Box::pin(futures_util::stream::iter([Err(gone)]));
                let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
                let ended = run(&mut terminal, &mut app, &mut h.io).await;
                let error = ended.expect_err("the read failed").to_string();
                assert_eq!(error, "the terminal went away");
                assert_eq!(declines(&mut h.commands), [false], "{ending}");
                continue;
            }
            _ => {
                let ctrl_c = ratatui::crossterm::event::KeyEvent::new(
                    KeyCode::Char('c'),
                    KeyModifiers::CONTROL,
                );
                let ctrl_c = ratatui::crossterm::event::Event::Key(ctrl_c);
                // The first closes the dialog as Esc does; the second quits.
                h.keys.send(ctrl_c.clone()).unwrap();
                h.keys.send(ctrl_c).unwrap();
            }
        }
        run_app(&mut app, &mut h.io).await;
        assert!(app.quit, "{ending}");
        assert_eq!(declines(&mut h.commands), [false], "{ending}");
    }
}

/// The exit guard's own revert-all, declined that way, goes with its
/// confirmation: a later light revert-all doesn't quit.
#[test]
fn a_quit_ends_the_exit_guards_revert_it_declines() {
    let mut app = armed(vec![heavy()]);
    ctrl_c(&mut app);
    press(&mut app, KeyCode::Char('q'));
    assert!(
        press(&mut app, KeyCode::Char('r')).is_empty(),
        "a confirmation"
    );
    assert!(matches!(
        modal(&app),
        Some(Modal::Confirm {
            change: Change::Revert(_),
            ..
        })
    ));
    assert_eq!(ctrl_c(&mut app).len(), 1, "declined");
    press(&mut app, KeyCode::Esc);
    let light = Entry {
        priority: Some(12),
        ..heavy()
    };
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Ledger(vec![light])),
    );
    press(&mut app, KeyCode::Char('u'));
    press(&mut app, KeyCode::Char('R'));
    advance(&mut app, CONFIRM_GUARD);
    let commands = press(&mut app, KeyCode::Char('y'));
    let [Command::Safety(SafetyCommand::Revert { req, .. })] = commands.as_slice() else {
        panic!("the light y reverts");
    };
    let (req, failed, left) = (*req, 0, Vec::new());
    worker(
        &mut app,
        WorkerEvent::Safety(SafetyEvent::Reverted { req, failed, left }),
    );
    assert!(!app.quit);
}

/// How a test ends the session a confirmation is for.
#[derive(Debug, Clone, Copy)]
enum Ending {
    /// `x`'s disconnect: the ending session's worker records it.
    Disconnect,
    /// The new session after a reconnect: its worker records it.
    NewSession,
}

/// End `site`'s session `how`, with a confirmation on screen, and return
/// the `declined` records written.
async fn end(mut site: Site, dir: &Path, how: Ending) -> Vec<Value> {
    assert!(matches!(modal(&site.app), Some(Modal::Confirm { .. })));
    let commands = match how {
        Ending::Disconnect => act(&mut site.app, Action::Disconnect),
        Ending::NewSession => {
            let generation = site.app.generation + 1;
            worker(&mut site.app, WorkerEvent::SessionStarted { generation })
        }
    };
    let declines = commands
        .iter()
        .filter(|c| {
            matches!(
                c,
                Command::Safety(SafetyCommand::Declined { ended: true, .. })
            )
        })
        .count();
    assert_eq!(declines, 1, "{how:?}: {commands:?}");
    site.send(commands).await;
    match how {
        // The session ends on the disconnect, its write worker after the
        // decline queued ahead of it.
        Ending::Disconnect => site.quit().await,
        // The site's one session stands in for the new one.
        Ending::NewSession => site.run_for(Duration::from_millis(100)).await,
    }
    site.stop().await;
    let records = audit(dir);
    records
        .into_iter()
        .filter(|r| r["event"] == "declined")
        .collect()
}

/// An agent's request on screen is its agent's session to record: the app
/// sends no decline of its own as the session ends, the agent's call is
/// answered with nothing sent, nothing is recorded as the TUI's, and the
/// agent's session records it once (a decline, or a refusal of the write
/// for want of an armed session).
#[cfg(feature = "mcp")]
#[tokio::test(start_paused = true)]
async fn an_agents_request_is_left_to_its_agent() {
    use super::mcp_approve::{armed_site, asking, shown, write as agent_write};
    use super::writes::writes_sent;
    for (how, reason, event) in [
        (Ending::Disconnect, "declined", "declined"),
        (Ending::NewSession, "not-armed", "write"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut site = armed_site(dir.path()).await;
        let call = asking(dir.path(), agent_write(2, 42, 8)).await;
        site.pump_until(|app| shown(app).is_some()).await;
        let commands = match how {
            Ending::Disconnect => act(&mut site.app, Action::Disconnect),
            Ending::NewSession => {
                let generation = site.app.generation + 1;
                worker(&mut site.app, WorkerEvent::SessionStarted { generation })
            }
        };
        let declined = |c: &Command| matches!(c, Command::Safety(SafetyCommand::Declined { .. }));
        assert!(!commands.iter().any(declined), "{how:?}: {commands:?}");
        site.send(commands).await;
        site.quit().await;
        let (_agent, answer) = super::site::bounded(call).await.unwrap();
        let body = &answer["result"]["structuredContent"];
        assert_eq!(body["reason"], reason, "{how:?}: {answer}");
        assert_eq!(writes_sent(&site), 0);
        let records = audit(dir.path());
        let ours = |r: &&Value| r["front_end"] == "tui" && r["event"] == "declined";
        assert_eq!(records.iter().filter(ours).count(), 0, "{records:?}");
        assert!(
            !records.iter().any(|r| r["why"] == SESSION_ENDED),
            "{records:?}"
        );
        let agents: Vec<&Value> = (records.iter())
            .filter(|r| r["front_end"] == "mcp" && r["outcome"]["result"] == "refused")
            .collect();
        let [answered] = agents.as_slice() else {
            panic!("{how:?}: one record of the agent's: {records:?}");
        };
        assert_eq!(
            (&answered["event"], &answered["outcome"]["why"]["reason"]),
            (&json!(event), &json!(reason)),
            "{how:?}: {answered}"
        );
        site.stop().await;
    }
}

/// Acceptance: a write preview and a revert-all's confirmation, each left
/// open as its session ends, by a disconnect or a new session, leave one
/// `declined` record each, with the reason `session-ended`, naming what
/// was declined; nothing is sent.
#[tokio::test(start_paused = true)]
async fn a_reconnect_records_the_preview_and_the_revert_it_closed() {
    for how in [Ending::Disconnect, Ending::NewSession] {
        let dir = tempfile::tempdir().unwrap();
        let mut site = lab(dir.path(), Safety::default(), Server::lab(100, LAB)).await;
        arm(&mut site).await;
        write(&mut site, "42", "8").await;
        let [declined] = end(site, dir.path(), how).await.try_into().unwrap();
        assert_eq!(declined["why"], SESSION_ENDED, "{how:?}: {declined}");
        assert_eq!(declined["tier"], "T2", "{declined}");
        let item = &declined["items"][0];
        assert_eq!(item["target"]["object"], "analog-output 1", "{declined}");
        assert_eq!(item["priority"], 8, "{declined}");

        let dir = tempfile::tempdir().unwrap();
        leave_ledger(dir.path(), &[earlier(State::Applied)]);
        let options = options(dir.path(), Safety::default(), false);
        let servers = vec![Server::lab(100, LAB)];
        let mut site = Site::start_with_options(servers, ClientLimits::default(), options).await;
        site.pump_until(|app| app.safety.policy.is_some()).await;
        site.press(KeyCode::Esc).await;
        arm(&mut site).await;
        site.press(KeyCode::Char('u')).await;
        site.press(KeyCode::Char('R')).await;
        advance(&mut site.app, CONFIRM_GUARD);
        let [declined] = end(site, dir.path(), how).await.try_into().unwrap();
        assert_eq!(declined["why"], SESSION_ENDED, "{how:?}: {declined}");
        assert_eq!(
            (&declined["revert"], &declined["device"]),
            (&json!([1]), &json!(LAB)),
            "{declined}"
        );
    }
}
