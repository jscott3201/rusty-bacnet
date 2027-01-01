//! A TUI session on a profile marks it served (#2979). From before it
//! builds the profile's transport until that has stopped, a one-shot write
//! on the profile is refused, naming the session (#3038), even when the
//! session's desk lost the race for the ledger's lock and so holds none.
//! While a write has the profile, the session doesn't connect: the UI shows
//! why, and a later try connects. Real B/IP sessions on loopback, through
//! the session's own connect.

use bacnet_tool::safety::FrontEnd;
use bacnet_tool::safety::lock::{lock, serving};
use tokio::sync::mpsc;

use super::cli_writes::workspace;
use super::network::plan;
use super::site::bounded;
use super::writes::options;
use super::*;
use crate::commands::write::desk::open;
use crate::core::guard::Reason;
use crate::core::writer::principal;
use crate::tui::profile::Safety;
use crate::tui::safety::SafetyEvent;
use crate::tui::worker::session::spawn;
use crate::tui::worker::{EVENT_CHANNEL_CAPACITY, EventSink};

/// The first event `wanted` picks, the others skipped.
pub(super) async fn until(
    events: &mut mpsc::Receiver<WorkerEvent>,
    wanted: impl Fn(&WorkerEvent) -> bool,
) -> WorkerEvent {
    loop {
        let event = bounded(events.recv()).await.expect("the session ended");
        if wanted(&event) {
            return event;
        }
    }
}

/// What a refusal names for the serving marker's holder, `named` (`bacnet
/// tui`) in this process: Windows can't read a locked file, so there the
/// holder goes unnamed (`bacnet_tool::safety::lock`).
pub(super) fn served_by(named: &str) -> String {
    if cfg!(windows) {
        "served by another bacnet process".into()
    } else {
        format!("served by {named} (pid {})", std::process::id())
    }
}

/// While a session runs on the profile, idle, a one-shot write's desk is
/// refused `workspace-locked`, naming the session, though the session's
/// desk lost the ledger's lock to another front end that has let it go
/// since. Once the session has ended, its client stopped, the write's desk
/// opens.
#[tokio::test(start_paused = true)]
async fn a_write_is_refused_while_a_tui_session_has_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let other = lock(dir.path(), "mcp").unwrap();
    let (sink, mut events) = EventSink::channel(EVENT_CHANNEL_CAPACITY);
    let (commands, rx) = mpsc::channel(16);
    let session = options(dir.path(), Safety::default(), false);
    let task = spawn(plan(None), sink, rx, session);
    until(&mut events, |event| {
        matches!(event, WorkerEvent::Safety(SafetyEvent::Ready { .. }))
    })
    .await;
    drop(other);
    let free = lock(dir.path(), "probe").expect("the session's desk holds no lock");
    drop(free);
    let write = workspace(dir.path(), false);
    let Err(refusal) = open(&write, "write", principal()) else {
        panic!("a write opened its desk beside the session");
    };
    assert_eq!(refusal.reason, Reason::WorkspaceLocked);
    let message = &refusal.message;
    assert!(message.contains(&served_by("bacnet tui")), "{message}");
    drop(commands);
    bounded(task).await.unwrap().unwrap();
    open(&write, "write", principal()).unwrap();
}

/// While a one-shot write has the profile, a session on it doesn't
/// connect: it builds nothing and reports why, naming the write, which the
/// UI shows as a failed connect. Tried again once the write has ended, it
/// connects.
#[tokio::test(start_paused = true)]
async fn a_session_waits_for_a_write_that_has_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let write = serving(dir.path(), &FrontEnd::Cli).unwrap();
    let start = || {
        let (sink, events) = EventSink::channel(EVENT_CHANNEL_CAPACITY);
        let (commands, rx) = mpsc::channel(16);
        let session = options(dir.path(), Safety::default(), false);
        (spawn(plan(None), sink, rx, session), events, commands)
    };
    let (task, mut events, commands) = start();
    let first = until(&mut events, |event| {
        matches!(
            event,
            WorkerEvent::ConnectFailed { .. } | WorkerEvent::Connected { .. }
        )
    })
    .await;
    let failure = connect_failure(&first).unwrap_or_else(|| panic!("{first:?}"));
    let named = served_by("a one-shot bacnet write");
    assert!(failure.summary.contains(&named), "{failure}");
    assert_eq!(failure.detail, failure.summary);
    bounded(task).await.unwrap().unwrap();
    drop(commands);
    let mut app = connected_app();
    worker(&mut app, first);
    let shown = screen(&mut app, 120, 40);
    assert!(shown.contains("this profile is served by"), "{shown}");

    drop(write);
    let (task, mut events, commands) = start();
    let again = until(&mut events, |event| {
        matches!(
            event,
            WorkerEvent::ConnectFailed { .. } | WorkerEvent::Connected { .. }
        )
    })
    .await;
    assert!(matches!(again, WorkerEvent::Connected { .. }), "{again:?}");
    drop(commands);
    bounded(task).await.unwrap().unwrap();
}
