//! The SC screen's worker (#967): follows the hub connector through the
//! transport handle (#956) and the observability API (#959).
//!
//! It runs beside the session loop under `join!` and ends when the loop
//! drops its stop sender. Each event becomes a report and a log line. A
//! session that subscribed before the dial hands its receiver over, so the
//! first connect reaches the timeline too. The
//! link status is polled once a second. The transport's broadcast never
//! waits for this worker: when the worker falls behind and the stream
//! reports `Lagged`, it reports a gap and resyncs from `connection_status()`.
//! The hub's certificates are read after each connect under a timeout, and
//! the read races the stop, so neither a busy connection lock nor the read
//! holds up the end of a session. No lock is held across another await.
//! With each poll go the hub connection records the link keeps for its
//! Network Port (#2852), dated by a UTC clock the worker lends it: the link
//! has no other wall clock in a client.

use std::future::Future;
use std::time::Duration;

use bacnet_client::client::BACnetClient;
use bacnet_transport::port::TransportPort;
use bacnet_transport::sc::ScEvent;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

use super::EventSink;
use crate::sc_doctor::CertSummary;
use crate::tui::app::sc::{Severity, describe};
use crate::tui::message::WorkerEvent;
use crate::tui::sc::{HubRecords, LinkEvent, LinkSnapshot, ScReport};

/// What one read of the connected hub gives: its certificates and the
/// report of the TLS session.
pub(crate) type HubTls = (
    Vec<CertSummary>,
    Option<Box<bacnet_ops::sc_report::ScTlsReport>>,
);

/// How often the link status is polled; heartbeat ages show seconds.
const STATUS_EVERY: Duration = Duration::from_secs(1);

/// Follow the hub connector until `stop` closes, when the client is SC.
///
/// `early` is a receiver subscribed before the client started: it holds the
/// first connect, which a subscription made here would miss (#1890).
pub(crate) async fn run<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    sink: &EventSink,
    stop: mpsc::Receiver<()>,
    early: Option<broadcast::Receiver<ScEvent>>,
) {
    #[cfg(feature = "sc-tls")]
    {
        use std::any::Any;
        type Sc = bacnet_transport::sc::ScTransport<bacnet_transport::sc_tls::TlsWebSocket>;
        if let Some(sc) = (client.transport() as &dyn Any).downcast_ref::<Sc>() {
            /// The longest the worker waits to read the hub's certificates.
            const CHAIN_WAIT: Duration = Duration::from_secs(2);
            // Without an early receiver, subscribe before the first
            // snapshot, so nothing falls between.
            let events = early.unwrap_or_else(|| sc.connection_events());
            let status = || sc.connection_status().into();
            let monitor = sc.link_monitor();
            {
                use bacnet_types::sc_port::ScPortStatus as _;
                monitor.lend_clock(Box::new(utc_before));
            }
            let records = || {
                use bacnet_transport::sc::ScActiveHub;
                use bacnet_types::sc_port::ScPortStatus as _;
                Some(HubRecords {
                    primary: monitor.hub_connection(ScActiveHub::Primary),
                    failover: monitor.hub_connection(ScActiveHub::Failover),
                })
            };
            let chain = || async {
                // A timeout drops the lock wait with the future.
                let info = tokio::time::timeout(CHAIN_WAIT, sc.hub_peer_info()).await;
                info.ok().flatten().map(|info| {
                    let tls = bacnet_ops::sc_report::ScTlsReport::of(info.tls().session());
                    let chain = crate::sc_doctor::summarize(info.tls().certificates());
                    (chain, Some(Box::new(tls)))
                })
            };
            pump(events, (status, records), chain, sink, stop).await;
        }
    }
    #[cfg(not(feature = "sc-tls"))]
    let _ = (client, sink, stop, early);
}

/// The UTC date and time `age` ago, as BACnet writes them: the clock the
/// worker lends the link to date its records with.
#[cfg(feature = "sc-tls")]
fn utc_before(
    age: Duration,
) -> Option<(
    bacnet_types::primitives::Date,
    bacnet_types::primitives::Time,
)> {
    let now = time::OffsetDateTime::now_utc();
    bacnet_date_time(now.checked_sub(time::Duration::try_from(age).ok()?)?)
}

/// `at` as a BACnet date and time; `None` before 1900 or after 2155, which
/// BACnet's year can't hold.
#[cfg(feature = "sc-tls")]
fn bacnet_date_time(
    at: time::OffsetDateTime,
) -> Option<(
    bacnet_types::primitives::Date,
    bacnet_types::primitives::Time,
)> {
    use bacnet_types::primitives::{Date, Time};
    let year = u8::try_from(at.year().checked_sub(1900)?).ok()?;
    let date = Date {
        year,
        month: u8::from(at.month()),
        day: at.day(),
        day_of_week: at.weekday().number_from_monday(),
    };
    let time = Time {
        hour: at.hour(),
        minute: at.minute(),
        second: at.second(),
        hundredths: u8::try_from(at.millisecond() / 10).ok()?,
    };
    Some((date, time))
}

fn log(event: &LinkEvent) {
    let (severity, text) = describe(event);
    match severity {
        Severity::Info => tracing::info!("SC: {text}"),
        Severity::Warn => tracing::warn!("SC: {text}"),
        Severity::Error => tracing::error!("SC: {text}"),
    }
}

/// The worker's loop over `events`, with `status` for snapshots and the
/// port's hub records, and `chain` for the hub's certificates.
pub(crate) async fn pump<S, R, C, F>(
    mut events: broadcast::Receiver<ScEvent>,
    (status, records): (S, R),
    chain: C,
    sink: &EventSink,
    mut stop: mpsc::Receiver<()>,
) where
    S: Fn() -> LinkSnapshot,
    R: Fn() -> Option<HubRecords>,
    C: Fn() -> F,
    F: Future<Output = Option<HubTls>>,
{
    let snapshot = || {
        sink.offer(WorkerEvent::Sc(ScReport::Status(status())));
        if let Some(records) = records() {
            sink.offer(WorkerEvent::Sc(ScReport::Records(Box::new(records))));
        }
    };
    // Read the chain, racing the stop: true when the session ended first.
    let certificates = async |stop: &mut mpsc::Receiver<()>| -> bool {
        let read = tokio::select! {
            biased;
            _ = stop.recv() => return true,
            read = chain() => read,
        };
        if let Some((chain, tls)) = read {
            sink.deliver(WorkerEvent::Sc(ScReport::Chain(chain, tls)))
                .await;
        }
        false
    };
    snapshot();
    if certificates(&mut stop).await {
        return;
    }
    let mut poll = tokio::time::interval(STATUS_EVERY);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut open = true;
    loop {
        tokio::select! {
            biased;
            () = sink.cancelled() => break,
            _ = stop.recv() => break,
            received = events.recv(), if open => match received {
                Ok(event) => {
                    let Some(event) = LinkEvent::from_event(event) else { continue };
                    log(&event);
                    let connected = matches!(event, LinkEvent::Connected { .. });
                    sink.deliver(WorkerEvent::Sc(ScReport::Event(event))).await;
                    if connected && certificates(&mut stop).await {
                        break;
                    }
                }
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!("SC: {missed} hub-connector events missed; resyncing");
                    sink.add_dropped(missed);
                    sink.deliver(WorkerEvent::Sc(ScReport::Gap { missed })).await;
                    snapshot();
                    if certificates(&mut stop).await {
                        break;
                    }
                }
                Err(RecvError::Closed) => open = false,
            },
            _ = poll.tick() => snapshot(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bacnet_transport::sc::ScConnectionState;

    fn snapshot() -> LinkSnapshot {
        LinkSnapshot {
            state: ScConnectionState::Connecting,
            hub: Some(bacnet_transport::sc::ScActiveHub::Failover),
            hub_vmac: None,
            heartbeat_age: None,
            heartbeat_rtt: None,
        }
    }

    /// A chain read that never finishes does not hold up the end of the
    /// session: the read races the stop.
    #[tokio::test(start_paused = true)]
    async fn a_stalled_chain_read_does_not_hold_the_stop() {
        let (_tx, events) = broadcast::channel(2);
        let (sink, _ui) = EventSink::channel(64);
        let (stop_tx, stop) = mpsc::channel(1);
        drop(stop_tx);
        let stalled = || std::future::pending::<Option<HubTls>>();
        tokio::time::timeout(
            Duration::from_secs(60),
            pump(events, (snapshot, || None), stalled, &sink, stop),
        )
        .await
        .expect("the stop ends the worker");
    }

    /// A worker that fell behind reports the gap, then resyncs the status,
    /// then goes on with the events still held; the sender never waited.
    #[tokio::test(start_paused = true)]
    async fn a_lagged_stream_reports_a_gap_and_resyncs() {
        let (tx, events) = broadcast::channel(2);
        for _ in 0..5 {
            tx.send(ScEvent::FailoverEngaged).unwrap();
        }
        let (sink, mut ui) = EventSink::channel(64);
        let (stop_tx, stop) = mpsc::channel(1);
        let pumped = pump(events, (snapshot, || None), || async { None }, &sink, stop);
        let reports = async {
            let mut seen = Vec::new();
            while seen.len() < 5 {
                match ui.recv().await {
                    Some(WorkerEvent::Sc(report)) => seen.push(report),
                    other => panic!("unexpected {other:?}"),
                }
            }
            drop(stop_tx);
            seen
        };
        let ((), seen) = tokio::join!(pumped, reports);
        assert_eq!(
            seen,
            [
                ScReport::Status(snapshot()),
                ScReport::Gap { missed: 3 },
                ScReport::Status(snapshot()),
                ScReport::Event(LinkEvent::FailoverEngaged),
                ScReport::Event(LinkEvent::FailoverEngaged),
            ]
        );
        assert_eq!(
            sink.dropped_counter()
                .load(std::sync::atomic::Ordering::Relaxed),
            3
        );
    }

    /// The port's records go with each status poll.
    #[tokio::test(start_paused = true)]
    async fn the_hub_records_go_with_each_poll() {
        use bacnet_types::constructed::BACnetSCHubConnection;
        let (_tx, events) = broadcast::channel(2);
        let (sink, mut ui) = EventSink::channel(64);
        let (stop_tx, stop) = mpsc::channel(1);
        let records = || {
            Some(HubRecords {
                primary: BACnetSCHubConnection::NEVER,
                failover: BACnetSCHubConnection::NEVER,
            })
        };
        let pumped = pump(events, (snapshot, records), || async { None }, &sink, stop);
        let reports = async {
            let mut seen = Vec::new();
            while seen.len() < 4 {
                match ui.recv().await {
                    Some(WorkerEvent::Sc(report)) => seen.push(report),
                    other => panic!("unexpected {other:?}"),
                }
            }
            drop(stop_tx);
            seen
        };
        let ((), seen) = tokio::join!(pumped, reports);
        let both = Box::new(records().unwrap());
        assert_eq!(
            seen,
            [
                ScReport::Status(snapshot()),
                ScReport::Records(both.clone()),
                ScReport::Status(snapshot()),
                ScReport::Records(both),
            ]
        );
    }

    /// The lent clock writes UTC as BACnet does: years from 1900, Monday
    /// as day 1, hundredths; a time BACnet's year can't hold has no date.
    #[cfg(feature = "sc-tls")]
    #[test]
    fn the_lent_clock_is_utc_as_bacnet_writes_it() {
        use bacnet_types::primitives::{Date, Time};
        // 2026-12-13 23:59:58.567 UTC, a Sunday.
        let at =
            time::OffsetDateTime::from_unix_timestamp_nanos(1_797_206_398_567_000_000).unwrap();
        assert_eq!(
            bacnet_date_time(at),
            Some((
                Date {
                    year: 126,
                    month: 12,
                    day: 13,
                    day_of_week: 7
                },
                Time {
                    hour: 23,
                    minute: 59,
                    second: 58,
                    hundredths: 56
                }
            ))
        );
        let early = time::OffsetDateTime::from_unix_timestamp(-2_208_988_801).unwrap();
        assert_eq!(bacnet_date_time(early), None);
        assert!(utc_before(Duration::ZERO).is_some());
        assert_eq!(utc_before(Duration::from_secs(u64::MAX)), None);
    }
}
