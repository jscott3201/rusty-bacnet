//! TUI tests.
//!
//! - `app_core`: `update` driven by synthetic keys and worker events, with no
//!   terminal.
//! - `bip6_worker`: the worker on a real B/IPv6 client on `::1`: its status
//!   line and a directed Who-Is to an IPv6 address.
//! - `frames`: `TestBackend` frames at 80x24 and 120x40, compared with
//!   insta snapshots in `snapshots/`.
//! - `inprocess`: discovery with real `BACnetServer`s and a client on the
//!   in-memory network of `site`.
//! - `browser`: the device browser against the lab device of
//!   `tests/support/lab.rs` on that network.
//! - `load`: a 1,000 events/s burst, and the render-time budget.
//! - `event_loop`: the `select!` loop on a `TestBackend` with scripted input.
//! - `network`: the Network screen against real B/IP transports and BBMDs
//!   on loopback; `network_frames`: its frames from synthetic events;
//!   `network_nat`: our FDT entry behind a NAT router; `network_bip6`: a
//!   B/IPv6 foreign device's registration on it and the status bar.
//! - `discovery`: the `:find` panel and the Networks tab, from synthetic
//!   events and against a real BBMD and `BACnetRouter`.
//! - `sc_profiles`: profiles created through the screen and reloaded, the
//!   refusal of an invalid SC profile before any dial, the flags-only path,
//!   and the SC connection screen's frames.
//! - `sc_screen`: the SC screen from synthetic reports, with its frames;
//!   `sc_hub`: the SC worker against in-process mTLS hubs; `sc_codes`: the
//!   error code a real failure reports, as the screen shows it; `sc_lint`:
//!   the credential lint on the preview, in the coordinator and on the SC
//!   screen.
//! - `mstp_monitor`: the MS/TP monitor and the safe-join wizard end to end,
//!   on the scripted ring of `bacnet-transport`'s `test-support`.
//! - `mstp_screen`: the MS/TP screen and the join confirmation from
//!   synthetic reports and keys, with their frames, and the sampler.
//! - `footer`: the footer and the status bar at 80, 120 and 200 columns:
//!   notices, hint priorities, the failure summary and the `FD` state.
//! - `help_keys`: the screen strip, help against the key map, and the
//!   command bar's syntax hints.
//! - `names`: object and device names (#1896): only the rows on screen
//!   are asked for, in one command a tick, free names cost nothing, and
//!   refusals and timeouts are kept apart; `names_site`: the reads through
//!   the per-device gate and the rate cap, against the lab device.
//! - `watch_rows`: watch rows' names, routed devices and column fit at
//!   80, 120 and 200 columns, and the name read against refusing devices.
//! - `device_mgmt`: `:dcc` and `:reinit` against the lab device: the
//!   requests on the wire, the audit records, and the password kept out
//!   of every file, frame and log; `device_mgmt_app`: their refusals and
//!   the masked prompt in `update` alone.
//!
//! Snapshot workflow: CI runs plain `cargo nextest run -p bacnet-cli`, where a
//! changed frame fails the test. After an intended UI change, run
//! `cargo insta test --test-runner nextest -p bacnet-cli` and then
//! `cargo insta review` to accept the new `.snap` files.

mod app_core;
mod bip6_worker;
mod browser;
mod build_retirement;
mod capture;
mod capture_frames;
mod capture_live;
mod capture_pcap;
mod capture_views;
mod cli_cert_files;
mod cli_delete_object;
mod cli_sc_cert;
#[cfg(feature = "sc-tls")]
mod cli_sc_cert_stage;
mod cli_write_ledger;
mod cli_write_refusals;
mod cli_write_served;
mod cli_writes;
mod connections;
#[cfg(unix)]
mod crash;
mod device_mgmt;
mod device_mgmt_app;
mod device_mgmt_capture;
mod device_mgmt_worker;
mod devices_layout;
mod discovery;
mod duplicates;
mod event_loop;
mod footer;
mod frames;
mod help_keys;
mod inprocess;
#[allow(dead_code)] // The integration tests use the rest.
#[path = "../../../tests/support/lab.rs"]
mod lab;
mod load;
#[cfg(feature = "mcp")]
mod mcp_agent_pane;
#[cfg(feature = "mcp")]
mod mcp_approve;
#[cfg(feature = "mcp")]
mod mcp_approve_keys;
#[cfg(feature = "mcp")]
mod mcp_approve_pages;
#[cfg(feature = "mcp")]
mod mcp_approve_revert;
#[cfg(feature = "mcp")]
mod mcp_attach;
#[cfg(feature = "mcp")]
mod mcp_cert_files;
#[cfg(feature = "mcp")]
mod mcp_writers;
mod mstp_join_audit;
mod mstp_layout;
mod mstp_monitor;
#[cfg(all(target_os = "linux", feature = "serial"))]
mod mstp_monitor_pty;
mod mstp_release;
mod mstp_scan;
mod mstp_scan_capture;
mod mstp_scan_lifecycle;
#[cfg(all(target_os = "linux", feature = "serial"))]
mod mstp_scan_native;
mod mstp_scan_retirement;
mod mstp_screen;
mod multicast_profile;
mod names;
mod names_cache;
mod names_filter;
mod names_site;
mod network;
mod network_bip6;
mod network_frames;
mod network_names;
mod network_nat;
mod network_notes;
mod passive_discovery;
mod passive_lifecycle;
mod passive_repairs;
mod passive_retention;
/// Reruns a test whose freed ephemeral port another process takes (#1877).
#[path = "../../../../bacnet-endpoint/tests/support/port_retry.rs"]
mod port_retry;
mod profile_ui;
mod request_gate;
mod routed_path_hint;
#[cfg(feature = "sc-tls")]
mod sc_codes;
#[cfg(feature = "sc-tls")]
mod sc_hub;
#[cfg(feature = "sc-tls")]
mod sc_hub_names;
mod sc_layout;
mod sc_lint;
mod sc_pin_file;
mod sc_profile_hub;
mod sc_profile_tls;
mod sc_profiles;
#[cfg(feature = "sc-tls")]
mod sc_reconnect;
mod sc_records;
mod sc_screen;
/// Loopback datagrams judged by their sender (#2718), shared with the CLI's
/// integration tests.
#[path = "../../../tests/support/sender.rs"]
mod sender;
mod serving_front_ends;
mod site;
mod stray_datagrams;
mod values;
mod watch;
mod watch_routed;
mod watch_rows;
mod writes;
mod writes_app;
mod writes_arrays;
mod writes_audit;
mod writes_by_instance;
mod writes_by_name;
mod writes_cert_files;
mod writes_confirm_pages;
mod writes_indexed;
mod writes_ledger;
mod writes_ledger_refused;
mod writes_outcomes;
mod writes_pages;
mod writes_revert;
mod writes_session_end;
mod writes_tiers;
mod writes_value_lines;

use std::net::Ipv4Addr;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use bacnet_ops::target::AddressStyle;
use bacnet_types::enums::Segmentation;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::app::picker::Picker;
use super::app::{Action, App, AppConfig, update};
use super::keymap::map_key;
use super::log_layer::LogRing;
use super::message::{Command, DeviceRow, Failure, WorkerEvent};
use crate::core::interfaces::Ipv4Interface;

/// One fixed start time per test process, so ages are exact offsets from it.
pub(super) fn t0() -> Instant {
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

/// `t0() + secs`.
pub(super) fn at(secs: u64) -> Instant {
    t0() + Duration::from_secs(secs)
}

/// A BACnet/IP app, before connecting, without colour.
pub(super) fn new_app(picker: Option<Picker>) -> App {
    App::new(
        AppConfig {
            transport: "BIP",
            style: AddressStyle::Bip,
            color: false,
            picker,
            join: None,
            passive: false,
            now: t0(),
        },
        LogRing::new(100),
    )
}

/// An app whose client is up at 10.0.0.1:47808.
pub(super) fn connected_app() -> App {
    let mut app = new_app(None);
    worker(
        &mut app,
        WorkerEvent::Connected {
            local: "10.0.0.1:47808".into(),
        },
    );
    app
}

/// The address `text` names, or for a label that names none (`"old"`) a
/// local one made from it, so rows with different labels are different
/// devices.
pub(super) fn address_of(text: &str) -> bacnet_ops::DeviceAddress {
    text.parse().unwrap_or_else(|_| {
        let mut mac = [0xEE, 0, 0, 0, 0, 0];
        for (i, octet) in text.bytes().enumerate() {
            mac[1 + i % 5] ^= octet.rotate_left(i as u32);
        }
        bacnet_ops::DeviceAddress::local(&mac).unwrap()
    })
}

/// A synthetic device row seen `seen` seconds after `t0()`.
pub(super) fn row(instance: u32, address: &str, vendor_id: u16, seen: u64) -> DeviceRow {
    DeviceRow {
        instance,
        at: address_of(address),
        address: address.into(),
        via: None,
        network: None,
        vendor_id,
        max_apdu: 1476,
        segmentation: Segmentation::NO_SEGMENTATION,
        last_seen: at(seen),
    }
}

/// A synthetic row for a device a router at `router` passed on: station
/// `station` on network `network`, written as the worker writes it.
pub(super) fn routed_row(
    instance: u32,
    (network, station): (u16, &[u8]),
    router: &str,
    vendor_id: u16,
    seen: u64,
) -> DeviceRow {
    let address = bacnet_ops::target::routed_station(network, station).expect("a station");
    let mut row = row(instance, &address, vendor_id, seen);
    row.network = Some(network);
    row.via = Some(router.into());
    row
}

/// Apply an action.
pub(super) fn act(app: &mut App, action: Action) -> Vec<Command> {
    update(app, action)
}

/// Apply a worker event.
pub(super) fn worker(app: &mut App, event: WorkerEvent) -> Vec<Command> {
    update(app, Action::Worker(event))
}

/// The failure a session reported in `event`, whether or not its
/// generation wraps it.
pub(super) fn connect_failure(event: &WorkerEvent) -> Option<&Failure> {
    match event {
        WorkerEvent::Session { event, .. } => connect_failure(event),
        WorkerEvent::ConnectFailed { error } => Some(error),
        _ => None,
    }
}

/// A session's failed start on a port the test picked and freed: when the
/// session's own bind found another socket on the port, its OS error, which
/// [`port_retry::rerun_on_lost_port`] reruns the test for (#2216). Any other
/// failure panics. Binding the port afterwards can't tell: a socket that held
/// the port and then let it go leaves that bind free (#2776).
pub(super) fn lost_port(failure: &Failure) -> std::io::Error {
    match failure.os_code.map(std::io::Error::from_raw_os_error) {
        Some(os) if port_retry::lost_to_another_socket(&os) => os,
        _ => panic!("the session failed, and not on a port another socket held: {failure}"),
    }
}

/// Press a key through the real keymap.
pub(super) fn press(app: &mut App, code: KeyCode) -> Vec<Command> {
    press_with(app, code, KeyModifiers::NONE)
}

/// Press a key with modifiers through the real keymap.
pub(super) fn press_with(app: &mut App, code: KeyCode, modifiers: KeyModifiers) -> Vec<Command> {
    match map_key(app, KeyEvent::new(code, modifiers)) {
        Some(action) => update(app, action),
        None => Vec::new(),
    }
}

/// Type text through the real keymap.
pub(super) fn type_text(app: &mut App, text: &str) {
    for ch in text.chars() {
        press(app, KeyCode::Char(ch));
    }
}

/// Move the app's clock to `now` with no other change. A frame is drawn
/// first, as the UI loop draws between ticks, so a dialog on screen has
/// been seen (its key guard runs from then).
pub(super) fn tick(app: &mut App, now: Instant) {
    render(app, 120, 40);
    let dropped = app.dropped;
    let log_generation = app.log.generation();
    update(
        app,
        Action::Tick {
            now,
            dropped,
            log_generation,
        },
    );
}

/// Move the app's clock forward by `by`.
pub(super) fn advance(app: &mut App, by: Duration) {
    let now = app.now + by;
    tick(app, now);
}

/// Instances of the visible rows, in order.
pub(super) fn visible(app: &mut App) -> Vec<u32> {
    app.settle();
    app.devices.visible().map(|r| r.instance).collect()
}

/// Draw one frame on a `width` x `height` test terminal.
pub(super) fn render(app: &mut App, width: u16, height: u16) -> Terminal<TestBackend> {
    app.settle();
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| super::view::draw(frame, app))
        .unwrap();
    terminal
}

/// The frame as text, one quoted line per row.
pub(super) fn screen(app: &mut App, width: u16, height: u16) -> String {
    render(app, width, height).backend().to_string()
}

/// Two interfaces for the picker.
pub(super) fn interfaces() -> Vec<Ipv4Interface> {
    vec![
        Ipv4Interface {
            name: "en0".into(),
            ip: Ipv4Addr::new(10, 0, 1, 5),
            broadcast: Ipv4Addr::new(10, 0, 1, 255),
        },
        Ipv4Interface {
            name: "en7".into(),
            ip: Ipv4Addr::new(192, 168, 50, 20),
            broadcast: Ipv4Addr::new(192, 168, 50, 255),
        },
    ]
}
