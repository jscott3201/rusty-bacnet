//! One front end serves a profile at a time (#3038): a TUI session and
//! `bacnet mcp serve` each hold the profile's serving marker while their
//! transport is up, so whichever starts second is refused, naming the
//! first. A passive session takes no marker. The
//! server here is the call `bacnet mcp serve` makes, in this process; the
//! CLI's integration tests (`cli_write_mcp.rs`) run the real server
//! against the TUI's call. Real B/IP sessions on loopback, through the
//! session's own connect.

use std::path::Path;

use bacnet_tool::safety::FrontEnd;
use bacnet_tool::safety::lock::serving;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::cli_write_served::{served_by, until};
use super::network::plan;
use super::site::bounded;
use super::writes::options;
use super::*;
use crate::tui::message::Command;
use crate::tui::profile::Safety;
use crate::tui::worker::session::spawn;
use crate::tui::worker::{EVENT_CHANNEL_CAPACITY, EventSink};

/// A session's task, its events, and the channel whose drop ends it.
type Session = (
    JoinHandle<Result<(), String>>,
    mpsc::Receiver<WorkerEvent>,
    mpsc::Sender<Command>,
);

/// A session on the profile whose workspace is `dir`, `passive` or not.
fn start(dir: &Path, passive: bool) -> Session {
    let (sink, events) = EventSink::channel(EVENT_CHANNEL_CAPACITY);
    let (commands, rx) = mpsc::channel(16);
    let session = options(dir, Safety::default(), passive);
    (spawn(plan(None), sink, rx, session), events, commands)
}

/// The session's answer to its connect: connected, listening (passive),
/// or failed.
async fn answer(events: &mut mpsc::Receiver<WorkerEvent>) -> WorkerEvent {
    until(events, |event| {
        matches!(
            event,
            WorkerEvent::ConnectFailed { .. }
                | WorkerEvent::Connected { .. }
                | WorkerEvent::PassiveListening { .. }
        )
    })
    .await
}

/// With `bacnet mcp serve` on the profile, a session doesn't connect: it
/// builds nothing and reports why, naming the server, which the UI shows
/// as a failed connect for the user to retry (`c`). Once the server has
/// exited, a retry connects.
#[tokio::test(start_paused = true)]
async fn a_session_is_refused_while_a_server_serves_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let server = serving(dir.path(), &FrontEnd::Mcp).unwrap();
    let (task, mut events, commands) = start(dir.path(), false);
    let refused = answer(&mut events).await;
    let failure = connect_failure(&refused).unwrap_or_else(|| panic!("{refused:?}"));
    let named = served_by("bacnet mcp serve");
    assert!(failure.summary.contains(&named), "{failure}");
    bounded(task).await.unwrap().unwrap();
    drop(commands);
    let mut app = connected_app();
    worker(&mut app, refused);
    let shown = screen(&mut app, 120, 40);
    assert!(shown.contains("this profile is served by"), "{shown}");

    drop(server);
    let (task, mut events, commands) = start(dir.path(), false);
    let again = answer(&mut events).await;
    assert!(matches!(again, WorkerEvent::Connected { .. }), "{again:?}");
    drop(commands);
    bounded(task).await.unwrap().unwrap();
}

/// While a session is connected on the profile, idle, `bacnet mcp serve`
/// on it is refused, naming the session, and so is a second session. Once
/// the session has ended, its client stopped, the server may start.
#[tokio::test(start_paused = true)]
async fn a_server_and_a_second_session_are_refused_beside_a_session() {
    let dir = tempfile::tempdir().unwrap();
    let (task, mut events, commands) = start(dir.path(), false);
    let connected = answer(&mut events).await;
    assert!(
        matches!(connected, WorkerEvent::Connected { .. }),
        "{connected:?}"
    );
    let refused = serving(dir.path(), &FrontEnd::Mcp).unwrap_err();
    assert!(refused.contains(&served_by("bacnet tui")), "{refused}");
    let (second, mut second_events, second_commands) = start(dir.path(), false);
    let failed = answer(&mut second_events).await;
    let failure = connect_failure(&failed).unwrap_or_else(|| panic!("{failed:?}"));
    assert!(
        failure.summary.contains(&served_by("bacnet tui")),
        "{failure}"
    );
    bounded(second).await.unwrap().unwrap();
    drop(second_commands);
    drop(commands);
    bounded(task).await.unwrap().unwrap();
    serving(dir.path(), &FrontEnd::Mcp).unwrap();
}

/// A passive session sends nothing and takes no marker: it starts
/// listening while another front end holds the marker, and leaves that
/// hold as it was. (Beside a real server on a B/IP profile it also needs
/// the profile's port shared; that is the transport's, not the marker's.)
#[tokio::test(start_paused = true)]
async fn a_passive_session_takes_no_marker() {
    let dir = tempfile::tempdir().unwrap();
    let server = serving(dir.path(), &FrontEnd::Mcp).unwrap();
    let (task, mut events, commands) = start(dir.path(), true);
    let listening = answer(&mut events).await;
    assert!(
        matches!(listening, WorkerEvent::PassiveListening { .. }),
        "{listening:?}"
    );
    let refused = serving(dir.path(), &FrontEnd::Tui).unwrap_err();
    assert!(
        refused.contains(&served_by("bacnet mcp serve")),
        "{refused}"
    );
    drop(commands);
    bounded(task).await.unwrap().unwrap();
    drop(server);
}
