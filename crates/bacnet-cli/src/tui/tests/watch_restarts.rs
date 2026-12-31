//! A watched device that restarts (#3233): the footer names it, with others
//! that did shortly before, and the log has a line for each with the time that
//! it gives.

use bacnet_test_support::wait_until_for;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;

use super::*;
use crate::tui::log_layer::{LogRing, RingLayer};
use crate::tui::watched::WatchEvent;

const SECOND: u32 = 101;
const SECOND_MAC: [u8; 6] = [10, 0, 0, 101, 0xBA, 0xC0];
const THIRD: u32 = 102;
/// What the lab device says that it is once it is another.
const OTHER: u8 = 42;
const THIRD_MAC: [u8; 6] = [10, 0, 0, 102, 0xBA, 0xC0];

/// The lab device as `instance` at 10.0.0.`octet`, that counts its restarts.
fn counting(octet: u8, instance: u32) -> Server {
    let quirks = Quirks {
        restarts: Some(1),
        ..Quirks::default()
    };
    Server {
        quirks,
        ..Server::lab(octet, instance)
    }
}

/// `servers`, discovered, with `rows` of each of their devices subscribed for
/// a while.
async fn watching(servers: Vec<Server>, rows: u32) -> Site {
    let devices: Vec<u32> = servers.iter().map(|server| server.instance).collect();
    let options = options(300, 10, 0);
    let mut site = Site::start_with_options(servers, ClientLimits::default(), options).await;
    site.who_is("", devices.len()).await;
    for device in devices {
        for input in 1..=rows {
            command(&mut site, &format!("watch {device} ai:{input}")).await;
        }
    }
    settle(&mut site).await;
    assert!(sources(&site).iter().all(is_cov), "{:?}", sources(&site));
    site.run_for(Duration::from_secs(60)).await;
    site
}

fn is_cov(source: &Source) -> bool {
    matches!(source, Source::Cov { .. })
}

/// Device `instance` at `mac` restarts, and announces itself.
fn restart(site: &Site, mac: &[u8; 6], instance: u32) {
    site.hub.quirks(mac, |quirks| {
        quirks.restarts = quirks.restarts.map(|times| times + 1);
    });
    site.hub.announce(mac, instance);
}

/// The notices of restarts that the footer got within `span`.
async fn notices(site: &mut Site, span: Duration) -> Vec<String> {
    let mut notices: Vec<String> = Vec::new();
    let end = tokio::time::Instant::now() + span;
    while tokio::time::Instant::now() < end {
        // A notice stays for four.
        site.run_for(Duration::from_secs(1)).await;
        let flash = site.app.flash.as_ref().map(|flash| flash.text.clone());
        let restart = flash.filter(|text| text.contains("restarted"));
        if let Some(text) = restart.filter(|text| notices.last() != Some(text)) {
            notices.push(text);
        }
        tick(&mut site.app, tokio::time::Instant::now().into_std());
    }
    notices
}

/// The log as the pane shows it, from here until the guard goes.
fn logged() -> (LogRing, tracing::subscriber::DefaultGuard) {
    let log = LogRing::new(1_000);
    let layer = RingLayer::new(log.clone()).with_filter(LevelFilter::INFO);
    let guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
    (log, guard)
}

/// The lines of `log` with `text`.
fn lines(log: &LogRing, text: &str) -> Vec<String> {
    let lines = log.tail(usize::MAX).into_iter().map(|line| line.text);
    lines.filter(|line| line.contains(text)).collect()
}

/// The client forgets what the device said of itself, and the device doesn't
/// say it again: of two announcements of another device there the hub looks
/// into the first at once, and into the second a while later.
async fn loses_its_name(site: &mut Site) {
    site.hub.quirks(&LAB_MAC, |quirks| quirks.nameless = true);
    site.hub.announce(&LAB_MAC, 4242);
    let quiet = notices(site, Duration::from_secs(20)).await;
    assert_eq!(quiet, [""; 0]);
    site.hub.announce(&LAB_MAC, 4242);
    site.run_for(Duration::from_secs(1)).await;
}

/// The device restarts so many times, and the footer tells of each.
async fn told_of_each(site: &mut Site, restarts: usize) {
    for _ in 0..restarts {
        restart(site, &LAB_MAC, LAB);
        let told = notices(site, Duration::from_secs(120)).await;
        assert_eq!(told, ["Device 100 restarted: commands may be lost."]);
        assert!(sources(site).iter().all(is_cov), "{:?}", sources(site));
    }
}

const PINNED: &str = "watching that address";

/// The device restarts, and its rows have to start again without a name for
/// it: they watch its address from then on, by new points of the hub. The
/// restart that had them do that is told, and so is the next.
#[tokio::test(start_paused = true)]
async fn a_restart_that_has_a_row_watch_its_address_is_told() {
    let (log, _guard) = logged();
    let mut site = watching(vec![counting(100, LAB)], 2).await;
    loses_its_name(&mut site).await;
    told_of_each(&mut site, 1).await;
    assert_eq!(lines(&log, PINNED), [""; 0]);
    told_of_each(&mut site, 1).await;
    assert_eq!(lines(&log, PINNED).len(), 2);
    told_of_each(&mut site, 2).await;
    site.stop().await;
}

/// A row was told of one restart, and watches the device's address since its
/// renewal was lost. The new point counts from one again, and the first restart
/// there is told.
#[tokio::test(start_paused = true)]
async fn a_restart_is_told_of_a_row_that_watches_its_address_since_the_last() {
    let (log, _guard) = logged();
    let mut site = watching(vec![counting(100, LAB)], 1).await;
    loses_its_name(&mut site).await;
    told_of_each(&mut site, 1).await;
    // With its retries.
    site.hub
        .quirks(&LAB_MAC, |quirks| quirks.swallow_first_cov = 4);
    let quiet = notices(&mut site, Duration::from_secs(600)).await;
    assert_eq!(quiet, [""; 0]);
    assert_eq!(lines(&log, PINNED).len(), 1);
    told_of_each(&mut site, 2).await;
    site.stop().await;
}

/// Two devices restart together, as after a power cut, and their times are read
/// seconds apart. The notice of the second names both, the rows of both stay
/// marked when it is gone, and the log has a line for each with its time.
#[tokio::test(start_paused = true)]
async fn devices_that_restart_together_are_told_together() {
    let (log, _guard) = logged();
    let mut site = watching(vec![counting(100, LAB), counting(101, SECOND)], 2).await;
    restart(&site, &LAB_MAC, LAB);
    restart(&site, &SECOND_MAC, SECOND);
    let mut footers = String::new();
    let from = tokio::time::Instant::now();
    let mut said = None;
    while from.elapsed() < Duration::from_secs(30) {
        site.run_for(Duration::from_millis(250)).await;
        let text = watch_screen(&mut site, 80, 24);
        let flash = site.app.flash.as_ref().map(|flash| flash.text.clone());
        if flash.is_some() && flash != said {
            footers.push_str(text.lines().last().unwrap());
            footers.push('\n');
        }
        said = flash;
    }
    assert_eq!(said, None, "the last notice is gone");
    let mut lines = lines(&log, "as it says itself");
    lines.sort();
    let screen = watch_screen(&mut site, 80, 24);
    let wide = watch_screen(&mut site, 120, 40);
    assert!(wide.contains(" RST ALM FLT OOS "), "{wide}");
    let text = format!("{footers}{screen}\n{}\n", lines.join("\n"));
    assert_snapshot!("watch_restarts_80x24", text);
    site.stop().await;
}

/// At 80 columns the line under the table names the selected row, subscribed or
/// polled, as before its device restarted: when the restart was noticed is on
/// one of its own.
#[tokio::test(start_paused = true)]
async fn the_line_under_the_table_names_a_row_that_restarted() {
    let mut polled = counting(101, SECOND);
    (polled.quirks.refuse_rpm, polled.quirks.refuse_cov) = (true, true);
    let servers = vec![counting(100, LAB), polled];
    let options = options(300, 10, 0);
    let mut site = Site::start_with_options(servers, ClientLimits::default(), options).await;
    site.who_is("", 2).await;
    command(&mut site, "watch 100 ai:1").await;
    command(&mut site, "watch 101 ai:1").await;
    settle(&mut site).await;
    let sources = sources(&site);
    assert!(is_cov(&sources[0]) && !is_cov(&sources[1]), "{sources:?}");
    let before = watch_screen(&mut site, 80, 24);
    assert!(!before.contains("noticed"), "{before}");
    // Polled by ReadProperty, the first announcement only teaches its time.
    site.hub.announce(&SECOND_MAC, SECOND);
    site.run_for(Duration::from_secs(120)).await;
    restart(&site, &LAB_MAC, LAB);
    restart(&site, &SECOND_MAC, SECOND);
    site.run_for(Duration::from_secs(200)).await;
    let mut text = String::new();
    for (row, key) in [(0, KeyCode::Up), (1, KeyCode::Down)] {
        site.press(key).await;
        assert_eq!(site.app.watch.selected(), row);
        text.push_str(&watch_screen(&mut site, 80, 24));
    }
    assert_snapshot!("watch_restarted_rows_80x24", text);
    site.stop().await;
}

/// The next notice names a device whose restart was found within the minute as
/// long as one of its rows is there.
#[tokio::test(start_paused = true)]
async fn a_device_whose_last_row_is_removed_leaves_the_notice() {
    let servers = [(100, LAB), (101, SECOND), (102, THIRD)];
    let servers = servers.map(|(octet, instance)| counting(octet, instance));
    let mut site = watching(servers.into(), 2).await;
    site.press(KeyCode::Char('3')).await;
    while site.app.watch.selected() > 0 {
        site.press(KeyCode::Up).await;
    }
    let seconds = Duration::from_secs(15);
    restart(&site, &LAB_MAC, LAB);
    let told = notices(&mut site, seconds).await;
    assert_eq!(told, ["Device 100 restarted: commands may be lost."]);
    site.press(KeyCode::Char('x')).await;
    restart(&site, &SECOND_MAC, SECOND);
    let told = notices(&mut site, seconds).await;
    let both = "2 devices restarted, commands may be lost: 101, 100";
    assert_eq!(told, [both]);
    site.press(KeyCode::Char('x')).await;
    let rows = site.app.watch.rows();
    assert!(rows.iter().all(|row| row.point.device != LAB));
    restart(&site, &THIRD_MAC, THIRD);
    let told = notices(&mut site, seconds).await;
    let both = "2 devices restarted, commands may be lost: 102, 101";
    assert_eq!(told, [both]);
    site.stop().await;
}

/// A device restarts, and in the same tick its row is given up, as the device
/// there says that it is another one now. It has no row any more, so the next
/// notice doesn't name it.
#[tokio::test(start_paused = true)]
async fn a_device_given_up_in_the_tick_of_its_restart_leaves_the_notice() {
    let (log, _guard) = logged();
    // Only a row that watches an address is given up so.
    let mut unsaid = counting(100, LAB);
    let quirks = &mut unsaid.quirks;
    (quirks.nameless, quirks.refuse_rpm, quirks.refuse_cov) = (true, true, true);
    let servers = vec![unsaid, counting(101, SECOND)];
    let options = options(300, 10, 0);
    let mut site = Site::start_with_options(servers, ClientLimits::default(), options).await;
    site.who_is("", 2).await;
    command(&mut site, "watch 100 ai:1").await;
    command(&mut site, "watch 101 ai:1").await;
    settle(&mut site).await;
    site.run_for(Duration::from_secs(60)).await;
    assert_eq!(lines(&log, PINNED).len(), 1);
    // It says that it is device 100, asked after an announcement of another.
    site.hub.quirks(&LAB_MAC, |quirks| quirks.nameless = false);
    site.hub.announce(&LAB_MAC, OTHER.into());
    site.run_for(Duration::from_secs(700)).await;
    // Polled by ReadProperty, the first announcement only teaches its time.
    site.hub.announce(&LAB_MAC, LAB);
    site.run_for(Duration::from_secs(700)).await;
    let times = |site: &Site| {
        let service = ConfirmedServiceChoice::READ_PROPERTY;
        let reads = site.hub.bodies_to(&LAB_MAC, service);
        reads.iter().filter(|read| read.ends_with(&[203])).count()
    };
    let before = times(&site);
    restart(&site, &LAB_MAC, LAB);
    let read = async || times(&site) > before;
    wait_until_for(Duration::from_secs(15), "a read of the time", read).await;
    site.hub
        .quirks(&LAB_MAC, |quirks| quirks.names = Some(OTHER));
    site.hub.announce(&LAB_MAC, OTHER.into());
    let mut told = Vec::new();
    site.pump_events_until(|event| {
        let now = tokio::time::Instant::now();
        match event {
            WorkerEvent::Watch(WatchEvent::Notice(text)) => told.push((now, text.clone())),
            WorkerEvent::Watch(WatchEvent::Source { row: 1, source }) => {
                assert!(matches!(source, Source::Failed(_)), "{source:?}");
                told.push((now, "given up".into()));
            }
            _ => {}
        }
        told.len() == 2
    })
    .await;
    assert_eq!(told[0].0, told[1].0, "in one tick: {told:?}");
    assert!(told.iter().any(|(_, text)| text == "given up"), "{told:?}");
    assert_eq!(site.app.watch.rows().len(), 1);
    restart(&site, &SECOND_MAC, SECOND);
    let mut told = notices(&mut site, Duration::from_secs(15)).await;
    let last = told.pop().unwrap();
    assert_eq!(last, "Device 101 restarted: commands may be lost.");
    site.stop().await;
}

/// A device whose rows are all subscribed restarts and doesn't say so: the list
/// finds that once a Who-Is has the device announce itself, also of a device
/// that takes no ReadPropertyMultiple.
#[tokio::test(start_paused = true)]
async fn a_who_is_finds_a_restart_that_nothing_announced() {
    for refuse_rpm in [false, true] {
        let mut server = counting(100, LAB);
        server.quirks.refuse_rpm = refuse_rpm;
        let mut site = watching(vec![server], 2).await;
        site.hub
            .quirks(&LAB_MAC, |quirks| quirks.restarts = Some(2));
        let quiet = notices(&mut site, Duration::from_secs(600)).await;
        assert_eq!(quiet, [""; 0], "{refuse_rpm}");
        site.who_is("", 1).await;
        let told = notices(&mut site, Duration::from_secs(15)).await;
        assert_eq!(told, ["Device 100 restarted: commands may be lost."]);
        site.stop().await;
    }
}

/// The footer at 80 columns has the whole notice for one device, whatever its
/// number and network are, and for several how many they are, what it means and
/// the last ones.
#[test]
fn the_notice_of_a_restart_fits_the_footer() {
    let mut app = connected_app();
    app.screen = Screen::Watch;
    let mut footers = String::new();
    for text in [
        "Device 65534:4194302 restarted: commands may be lost.",
        "2 devices restarted, commands may be lost: 2002, 2001",
        "12 devices restarted, commands may be lost: 2:2012, 2:2011, 2:2010, 2:2009",
    ] {
        let notice = WatchEvent::Notice(text.into());
        worker(&mut app, WorkerEvent::Watch(notice));
        let text = screen(&mut app, 80, 24);
        footers.push_str(text.lines().last().unwrap());
        footers.push('\n');
    }
    assert_snapshot!("watch_restarts_footer_80", footers);
}

/// One row restarted, that of a routed device: its line has the network too.
/// It is there only while the row is selected, but the table keeps its height
/// as the selection moves to a row that didn't restart.
#[test]
fn the_table_keeps_its_height_as_the_selection_leaves_a_restarted_row() {
    let mut app = connected_app();
    let mut routed = row(2001, "10.0.0.9:47808", 1, 0);
    routed.network = Some(2);
    for found in [routed, row(1001, "10.0.0.2:47808", 1, 0)] {
        worker(&mut app, WorkerEvent::Discovered(found));
    }
    for (row, line) in [(1, "watch 2:2001 ai:1"), (2, "watch 1001 ai:1")] {
        press(&mut app, KeyCode::Char(':'));
        type_text(&mut app, line);
        press(&mut app, KeyCode::Enter);
        let source = Source::Cov { lifetime: 300 };
        worker(
            &mut app,
            WorkerEvent::Watch(WatchEvent::Source { row, source }),
        );
    }
    app.screen = Screen::Watch;
    let at = app.now;
    worker(
        &mut app,
        WorkerEvent::Watch(WatchEvent::Restarted { row: 1, at }),
    );
    let mut heights = Vec::new();
    for (selected, key) in [(0, KeyCode::Home), (1, KeyCode::End)] {
        press(&mut app, key);
        assert_eq!(app.watch.selected(), selected);
        let text = screen(&mut app, 80, 24);
        let noticed = text.contains(" restart of device 2:2001 noticed 0s ago");
        assert_eq!(noticed, selected == 0, "{text}");
        let mut lines = text.lines();
        heights.push(lines.position(|line| line.contains("COV, lifetime 300 s")));
    }
    assert!(
        heights[0].is_some() && heights[0] == heights[1],
        "{heights:?}"
    );
}
