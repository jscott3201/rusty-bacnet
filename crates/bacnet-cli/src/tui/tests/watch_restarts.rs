//! A watched device that restarts (#3233): the footer names it, with others
//! that did shortly before, and the log has a line for each with the time that
//! it gives.

use tracing_subscriber::Layer;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;

use super::*;
use crate::tui::log_layer::{LogRing, RingLayer};
use crate::tui::watched::WatchEvent;

const SECOND: u32 = 101;
const SECOND_MAC: [u8; 6] = [10, 0, 0, 101, 0xBA, 0xC0];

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
