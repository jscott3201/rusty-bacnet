//! The SC screen's port rows (#2852): this node's record of its connection
//! to each hub, as its Network Port serves it and `read` shows it, decoded
//! by the shared formatter; a hub's error details quoted, escapes and all.
//! Frames at 80x24, 120x40 and 200x50.

use bacnet_transport::sc::ScActiveHub;
use bacnet_types::constructed::BACnetSCHubConnection;
use bacnet_types::enums::{ErrorClass, ErrorCode, ScConnectionState};
use bacnet_types::primitives::{Date, Time};
use insta::assert_snapshot;

use super::sc_lint::credentials;
use super::sc_screen::{PRIMARY_VMAC, connected, identity, sc, sc_app};
use super::*;
use crate::tui::app::sc::View;
use crate::tui::app::watch::Screen;
use crate::tui::sc::{HubRecords, LinkEvent, ScReport};

/// 2026-12-11, a Friday, at `hour`:`minute` UTC.
fn at_utc(hour: u8, minute: u8) -> (Date, Time) {
    (
        Date {
            year: 126,
            month: 12,
            day: 11,
            day_of_week: 5,
        },
        Time {
            hour,
            minute,
            second: 0,
            hundredths: 0,
        },
    )
}

/// The primary connected after the failover dial failed, with details the
/// hub sent that hold a terminal escape.
fn records() -> HubRecords {
    HubRecords {
        primary: BACnetSCHubConnection {
            connection_state: ScConnectionState::CONNECTED,
            connect_timestamp: at_utc(10, 0),
            ..BACnetSCHubConnection::NEVER
        },
        failover: BACnetSCHubConnection {
            connection_state: ScConnectionState::FAILED_TO_CONNECT,
            connect_timestamp: at_utc(9, 58),
            error: Some((ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR)),
            error_details: Some("cert \u{1b}[31mexpired".into()),
            ..BACnetSCHubConnection::NEVER
        },
    }
}

fn session() -> App {
    let mut app = sc_app();
    worker(
        &mut app,
        WorkerEvent::Connected {
            local: "22:10:20:30:40:50".into(),
        },
    );
    sc(&mut app, ScReport::Dialing(identity()));
    // Read credentials, so the wide frame is the same in every build.
    let checked = Ok(credentials(Vec::new()));
    sc(&mut app, ScReport::Credentials(Box::new(checked)));
    tick(&mut app, at(1));
    sc(
        &mut app,
        ScReport::Status(connected(ScActiveHub::Primary, PRIMARY_VMAC)),
    );
    sc(
        &mut app,
        ScReport::Event(LinkEvent::Connected {
            hub: ScActiveHub::Primary,
            hub_vmac: PRIMARY_VMAC,
        }),
    );
    tick(&mut app, at(2));
    app.screen = Screen::Sc;
    app
}

const PRIMARY: &str = "connected: connect 2026-12-11 Fri 10:00, disconnect unspecified";

#[test]
fn the_port_rows_show_each_hubs_record_decoded() {
    let mut app = session();
    app.sc.view = View::Records;
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("No port records yet"), "{text}");
    sc(&mut app, ScReport::Records(Box::new(records())));
    for (width, height) in [(80, 24), (120, 40), (200, 50)] {
        let text = screen(&mut app, width, height);
        assert!(text.contains("[Port rows]"), "{width}x{height}\n{text}");
        // The escape is shown by its code, never sent to the terminal.
        assert!(!text.contains('\u{1b}'), "{width}x{height}\n{text}");
        if width >= 120 {
            assert!(text.contains(PRIMARY), "{width}x{height}\n{text}");
        }
        for part in [r#"details "cert"#, r#"\u{1b}[31mexpired""#] {
            assert!(text.contains(part), "{part} {width}x{height}\n{text}");
        }
        assert_snapshot!(format!("sc_port_rows_{width}x{height}"), text);
    }
}

/// Tab steps from the doctor to the port rows and on to the credentials;
/// Shift-Tab steps back.
#[test]
fn tab_reaches_the_port_rows() {
    let mut app = session();
    for view in [View::Doctor, View::Records, View::Credentials, View::Status] {
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.sc.view, view);
    }
    press(&mut app, KeyCode::BackTab);
    press(&mut app, KeyCode::BackTab);
    assert_eq!(app.sc.view, View::Records);
}
