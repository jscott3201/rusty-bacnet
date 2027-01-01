//! The watch list's worker: a front end on the watch hub
//! ([`bacnet_ops::watch`], #2115), which holds the managed COV
//! subscriptions with finite lifetimes, polls what a device won't
//! subscribe, and cancels on removal.
//!
//! Each row holds a lease on its point and reads the point's sample stream,
//! so every value reaches the row's history and the CSV log, whatever the
//! hub folds together. A row names its device by instance, so its point
//! follows the instance (#2795): the hub watches it where the device
//! answers, and moves it, row and all, once its own reads say the device
//! went elsewhere; the list is told in a notice. [`run`] is polled beside
//! the session loop under
//! `join!`, like the browser, and its loop's arms never await. When the
//! session ends it shuts the hub down, which cancels every subscription
//! (Clauses 13.14.2 and 13.15.2), waiting at most [`CANCEL_WAIT`] for the
//! devices; the lifetimes bound whatever it couldn't cancel.

pub(crate) mod csv;
mod restarts;
pub(crate) mod sample;

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bacnet_ops::label::{kebab, object_label};
use bacnet_ops::limits::RequestLimits;
use bacnet_ops::target::AddressStyle;
use bacnet_ops::watch::hub::{
    self, Backoff, Hub, Lease, Lifetime, MissingDevice, Reads, Samples, Snapshot,
};
use bacnet_ops::watch::{Binding, Moved, Point as WatchPoint, Watched, Why};
use bacnet_ops::{Client, DeviceAddress};
use bacnet_transport::port::TransportPort;
use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::sync::mpsc;
use tokio::time::Instant;

use self::csv::{CsvLog, field};
use self::restarts::Restarts;
use self::sample::{Details, Taken, Writer, Written};
use super::EventSink;
use crate::tui::message::{Command, WorkerEvent};
use crate::tui::watched::{Point, RowId, Source, WatchCommand, WatchEvent, WatchStats};

/// Default `--cov-lifetime`, in seconds.
pub(crate) const DEFAULT_COV_LIFETIME: u32 = 300;
/// Default `--poll-interval`, in seconds.
pub(crate) const DEFAULT_POLL_SECS: u64 = 10;
/// Rows a session may watch: real devices have small COV tables.
pub(crate) const MAX_ROWS: usize = 100;
/// How often samples and changes go to the UI.
const TICK: Duration = Duration::from_millis(250);
/// Samples a row keeps between ticks; older ones are dropped and counted.
pub(crate) const PENDING_PER_ROW: usize = 32;
/// How long the end of a session waits for its cancels.
pub(crate) const CANCEL_WAIT: Duration = Duration::from_secs(5);
/// A confirmed request with every retry at the CLI's defaults: a 6 s APDU
/// timeout, sent four times.
pub(crate) const DEFAULT_REQUEST_BUDGET: Duration = Duration::from_secs(24);

/// The watch list's settings.
#[derive(Debug, Clone)]
pub(crate) struct WatchOptions {
    /// Subscription lifetime in seconds.
    pub(crate) lifetime: u32,
    /// The time from the start of one poll of a device to the next.
    pub(crate) poll_every: Duration,
    /// The profile workspace, where CSV logs go.
    pub(crate) workspace: Option<PathBuf>,
    /// How long one confirmed request can take with its retries; renewals
    /// go at least this long before a lifetime ends.
    pub(crate) request_budget: Duration,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            lifetime: DEFAULT_COV_LIFETIME,
            poll_every: Duration::from_secs(DEFAULT_POLL_SECS),
            workspace: None,
            request_budget: DEFAULT_REQUEST_BUDGET,
        }
    }
}

/// The hub's settings for the watch list: what a row shows (its value
/// with Status_Flags, named, with its units and state texts), polls down
/// to a second apart, a silent device probed after 2 s doubling to a
/// minute, a failed subscription tried again after 30 s doubling to five
/// minutes, and a row whose device was never in the table given up.
pub(crate) fn hub_options(options: &WatchOptions) -> hub::WatchOptions {
    let lifetime = Lifetime::new(options.lifetime).unwrap_or(Lifetime::DEFAULT);
    hub::WatchOptions {
        lifetime,
        renewal_margin: hub::renewal_margin(lifetime.secs(), options.request_budget),
        poll_every: options.poll_every,
        poll_floor: Duration::from_secs(1),
        poll_backoff: Backoff {
            first: Duration::from_secs(2),
            longest: Duration::from_secs(60),
        },
        retry_cov: Backoff {
            first: Duration::from_secs(30),
            longest: Duration::from_secs(300),
        },
        missing: MissingDevice::Fail,
        reads: Reads::value(),
        samples: PENDING_PER_ROW,
        // The list's own MAX_ROWS is the user's limit. The hub's cap also
        // counts points still cancelling, which the list never counted,
        // and no fixed multiple of the rows bounds those: removing rows on
        // a silent device and adding new ones queues cancels that take up
        // to the cancel's give-up each. So the cap is only a backstop, far
        // above what removing and re-adding rows by hand could reach.
        max_points: MAX_ROWS * 100,
        ..hub::WatchOptions::default()
    }
}

/// A row's point as the hub watches it, following its device's instance
/// on the row's network (#2795): Present_Value by SubscribeCOV on the
/// object, any other property by SubscribeCOVProperty.
pub(crate) fn hub_point(point: &Point) -> WatchPoint {
    let watched = if point.whole_object() {
        Watched::Object
    } else {
        Watched::Property {
            property: point.property,
            index: None,
        }
    };
    WatchPoint {
        device: Binding::Follows {
            instance: point.device,
            network: point.network,
        },
        object: point.object,
        watched,
    }
}

/// What a row's snapshot says its source is: `None` until its start
/// ends, and while the hub is between the steps of one change.
fn source_of(snapshot: &Snapshot, lifetime: u32) -> Option<Source> {
    match (&snapshot.why, snapshot.source) {
        // Its device silent, a row keeps its subscription.
        (None | Some(Why::NoAnswer(_) | Why::Unanswered), Some(hub::Source::Cov)) => {
            Some(Source::Cov { lifetime })
        }
        (Some(Why::Missing | Why::Moved { .. } | Why::Replaced { .. } | Why::Unconfirmed), _) => {
            snapshot.note.clone().map(Source::Failed)
        }
        (Some(why), Some(hub::Source::Poll)) => Some(Source::Polled(match why {
            Why::Refused(error) => format!("COV refused: {error}"),
            Why::ForeignSender { sender } => {
                format!("notifications name device {sender}, which can't be told apart")
            }
            Why::NoAnswer(error) => format!("no answer: {error}"),
            Why::Unanswered => "the device answers, but not for this point".to_string(),
            Why::Full(error) => format!("COV table full: {error}"),
            Why::Lapsed(Some(error)) => format!("renewal failed: {error}"),
            Why::Lapsed(None) => "renewal stopped".to_string(),
            other => format!("polled: {other:?}"),
        })),
        _ => None,
    }
}

struct Row {
    point: Point,
    lease: Lease,
    samples: Samples,
    /// The source last reported.
    source: Source,
    /// Samples the stream had dropped at the last tick.
    dropped: u64,
    /// Whether its start was over at the last tick.
    started: bool,
    /// The device's latest move the row was told of.
    moved: Option<Moved>,
    /// The count of the last restart the row was told of, by its point of the
    /// hub (#3233).
    restarts: u64,
    /// Writes its values out with the format of its first read.
    writer: Writer,
}

type Closing = Pin<Box<dyn Future<Output = ()> + Send>>;

struct State<'s, T: TransportPort + 'static> {
    sink: &'s EventSink,
    options: &'s WatchOptions,
    hub: Hub<T>,
    /// How the link writes addresses, for the notices.
    style: AddressStyle,
    rows: BTreeMap<RowId, Row>,
    /// Notifications the hub's receiver had lost at the last tick.
    lagged: u64,
    csv: Option<CsvLog>,
    closing: Vec<CsvLog>,
    outbox: VecDeque<WatchEvent>,
    stats: WatchStats,
    /// The devices that restarted lately.
    restarts: Restarts,
}

impl<'s, T: TransportPort + 'static> State<'s, T> {
    fn source(&mut self, row: RowId, source: Source) {
        self.outbox.push_back(WatchEvent::Source { row, source });
    }

    fn command(&mut self, command: WatchCommand) {
        match command {
            WatchCommand::Add { row, point, at } => self.add(row, point, at),
            WatchCommand::Remove { row } => self.remove(row),
            WatchCommand::Csv(on) => self.csv(on),
        }
    }

    /// Drop a row. The hub cancels what the point holds once its last
    /// lease goes; what waited for its first read is lost with it, and
    /// counted. No notice names its device any more if it was the last.
    fn remove(&mut self, id: RowId) {
        if let Some(row) = self.rows.remove(&id) {
            self.sink.add_dropped(row.writer.held());
            let device = row.point.device_label();
            let mut others = self.rows.values();
            if others.all(|row| row.point.device_label() != device) {
                self.restarts.forget(&device);
            }
        }
    }

    fn add(&mut self, id: RowId, point: Point, at: Option<DeviceAddress>) {
        if self.rows.len() >= MAX_ROWS || self.rows.contains_key(&id) {
            self.source(id, Source::Failed(format!("at most {MAX_ROWS} rows")));
            return;
        }
        if at.is_none() {
            let missing = format!("device {} is not in the device table", point.device);
            self.source(id, Source::Failed(missing));
            return;
        }
        match self.hub.watch(hub_point(&point)) {
            Ok(lease) => {
                let samples = lease.samples();
                self.rows.insert(
                    id,
                    Row {
                        point,
                        lease,
                        samples,
                        source: Source::Starting,
                        dropped: 0,
                        started: false,
                        moved: None,
                        restarts: 0,
                        writer: Writer::new(point),
                    },
                );
            }
            Err(error) => self.source(id, Source::Failed(error.to_string())),
        }
    }

    /// Watch row `id` at the address its device answers at now, by its
    /// address: the hub can't follow a device that won't say which it is.
    fn pin(&mut self, id: RowId) {
        let Some(row) = self.rows.get_mut(&id) else {
            return;
        };
        let mut point = row.lease.point();
        let at = row.lease.at();
        tracing::info!(
            "watch row {id}: device {} won't say which it is at {}; watching that address",
            row.point.device_label(),
            at.styled(self.style)
        );
        point.device = Binding::At(at);
        match self.hub.watch(point) {
            Ok(lease) => {
                row.samples = lease.samples();
                row.dropped = 0;
                row.started = false;
                // The new point counts from one again.
                row.restarts = 0;
                row.lease = lease;
            }
            Err(error) => {
                let failed = Source::Failed(error.to_string());
                self.outbox.push_back(WatchEvent::Source {
                    row: id,
                    source: failed,
                });
            }
        }
    }

    fn csv(&mut self, on: bool) {
        let notice = match (on, self.csv.take(), &self.options.workspace) {
            (true, Some(log), _) => {
                let text = format!("Already logging to {}.", log.path.display());
                self.csv = Some(log);
                text
            }
            (true, None, None) => {
                "CSV logs go to a profile workspace; connect with a profile to log.".into()
            }
            (true, None, Some(dir)) => match CsvLog::open(dir) {
                Ok(log) => {
                    let text = format!("Logging watched values to {}.", log.path.display());
                    self.csv = Some(log);
                    text
                }
                Err(error) => error,
            },
            (false, Some(log), _) => {
                let text = format!("Stopped logging to {}.", log.path.display());
                self.closing.push(log);
                text
            }
            (false, None, _) => "Not logging.".into(),
        };
        tracing::info!("{notice}");
        self.outbox.push_back(WatchEvent::Notice(notice));
    }

    /// Every tick: hand each row's new values to the UI and the CSV, report
    /// a changed source, count what was lost, and report the counters. The
    /// `last`, as the session ends, lets out what waits for a first read.
    fn tick(&mut self, rate: &RequestLimits, last: bool) {
        let lifetime = self.options.lifetime;
        let mut samples = Vec::new();
        let mut gone = Vec::new();
        let mut moves = Vec::new();
        let mut restarts = BTreeMap::new();
        let mut pinned = Vec::new();
        for (&id, row) in &mut self.rows {
            let snapshot = row.lease.snapshot();
            if let Some(restarted) = &snapshot.restarted
                && restarted.count != row.restarts
            {
                row.restarts = restarted.count;
                restarts.insert(row.point.device_label(), restarted.at.clone());
                self.outbox.push_back(WatchEvent::Restarted {
                    row: id,
                    at: Instant::now().into_std(),
                });
            }
            if snapshot.why == Some(Why::Unconfirmed) {
                // Its device doesn't name itself, so the hub can't follow
                // it for now (#2795): the row watches its address, as the
                // list did before following.
                pinned.push(id);
                continue;
            }
            if snapshot.moved != row.moved {
                row.moved.clone_from(&snapshot.moved);
                if let Some(moved) = &snapshot.moved {
                    tracing::info!(
                        "watch row {id}: device {} answers at {} now, moved from {}",
                        row.point.device_label(),
                        moved.to.styled(self.style),
                        moved.from.styled(self.style)
                    );
                    let (from, to) = (moved.from.styled(self.style), moved.to.styled(self.style));
                    let notice = (row.point.device_label(), from, to);
                    if !moves.contains(&notice) {
                        moves.push(notice);
                    }
                }
            }
            let polled = snapshot.source == Some(hub::Source::Poll);
            let mut taken = Taken::default();
            while let Some(sample) = row.samples.try_next() {
                row.writer.take(sample, polled, &mut taken);
            }
            if row.started || last {
                // The start was over a tick ago, so its first read was
                // handed on by now: one not among the samples was lost.
                row.writer.release(polled, &mut taken);
            }
            row.started = snapshot.state != hub::Phase::Starting;
            for Details { name, units } in taken.details {
                self.outbox.push_back(WatchEvent::Details {
                    row: id,
                    name,
                    units,
                });
            }
            for written in taken.written {
                if let Some(log) = &self.csv
                    && !log.line(csv_line(&row.point, &written))
                {
                    self.sink.add_dropped(1);
                }
                samples.push((id, written.shown));
            }
            let dropped = row.samples.dropped();
            self.sink.add_dropped(dropped - row.dropped + taken.dropped);
            row.dropped = dropped;
            if let Some(source) = source_of(&snapshot, lifetime)
                && source != row.source
            {
                match &source {
                    Source::Cov { .. } => tracing::info!(
                        "watch row {id}: subscribed to {} on device {} for {lifetime} s",
                        object_label(row.point.object),
                        row.point.device
                    ),
                    Source::Polled(reason) | Source::Failed(reason) => {
                        tracing::info!("watch row {id}: {reason}");
                    }
                    Source::Starting => {}
                }
                if snapshot.state == hub::Phase::Gone {
                    // Nothing watches it any more.
                    gone.push(id);
                }
                row.source = source.clone();
                self.outbox
                    .push_back(WatchEvent::Source { row: id, source });
            }
        }
        for id in pinned {
            self.pin(id);
        }
        for (device, from, to) in moves {
            self.outbox.push_back(WatchEvent::Notice(format!(
                "Device {device} moved from {from} to {to}; its watch rows follow it."
            )));
        }
        if let Some(notice) = self.restarts.told(restarts, Instant::now()) {
            self.outbox.push_back(WatchEvent::Notice(notice));
        }
        // After that, so that the next notice names no device whose last row
        // was told of its restart just now.
        for id in gone {
            self.remove(id);
        }
        if !samples.is_empty() {
            samples.sort_by_key(|(_, sample)| sample.at);
            self.sink
                .offer(WorkerEvent::Watch(WatchEvent::Samples(samples)));
        }
        let hub_stats = self.hub.stats();
        self.sink
            .add_dropped(hub_stats.lagged.saturating_sub(self.lagged));
        self.lagged = hub_stats.lagged;
        let stats = WatchStats {
            subscriptions: hub_stats.cov + hub_stats.cancelling,
            recent_requests: rate.recent(),
            agent_requests: rate.recent_agents(),
            csv: self.csv.as_ref().map(|log| log.path.display().to_string()),
        };
        if stats != self.stats {
            self.stats = stats.clone();
            // Only the newest counters matter: the outbox holds one.
            self.outbox
                .retain(|event| !matches!(event, WatchEvent::Stats(_)));
            self.outbox.push_back(WatchEvent::Stats(stats));
        }
    }

    /// Queue what waits in the outbox, keeping it when the UI's channel is
    /// full.
    fn send_outbox(&mut self) {
        while let Some(event) = self.outbox.pop_front() {
            if let Some(event) = self.sink.offer_or_keep(WorkerEvent::Watch(event)) {
                if let WorkerEvent::Watch(event) = event {
                    self.outbox.push_front(event);
                }
                break;
            }
        }
    }
}

/// One CSV line: the value in full, not the screen's rounding.
fn csv_line(point: &Point, written: &Written) -> String {
    let value = match &written.logged {
        Ok(value) => value.clone(),
        Err(error) => format!("error: {error}"),
    };
    let (at, source) = (written.time, written.source);
    let flags = written
        .shown
        .flags
        .map(|flags| flags.badges().concat())
        .unwrap_or_default();
    format!(
        "{at},{},{},{},{},{},{source},{}",
        point.device,
        field(&object_label(point.object)),
        field(&kebab(point.property)),
        field(&value),
        flags,
        point.network.map(|n| n.to_string()).unwrap_or_default(),
    )
}

/// The watch list's hub over `client`, with how its link writes
/// addresses. The session makes it before the MCP listener's, so it takes
/// the client's first range of subscriber process identifiers whatever
/// order the workers start in (#2185).
pub(crate) fn hub<T: TransportPort + 'static>(
    client: &Client<T>,
    options: &WatchOptions,
) -> Result<(Hub<T>, AddressStyle), String> {
    let hub = Hub::new(client.clone(), hub_options(options)).map_err(|error| error.to_string())?;
    Ok((hub, client.address_style()))
}

/// Serve watch commands on `hub` until `commands` closes or the session
/// is cancelled, then shut the hub down, cancelling every subscription.
pub(crate) async fn run<T: TransportPort + 'static>(
    hub: Result<(Hub<T>, AddressStyle), String>,
    sink: &EventSink,
    mut commands: mpsc::Receiver<Command>,
    rate: &Arc<RequestLimits>,
    options: &WatchOptions,
) {
    let (hub, style) = match hub {
        Ok(hub) => hub,
        Err(error) => {
            tracing::error!("the watch list can't start: {error}");
            return;
        }
    };
    let mut state = State {
        sink,
        options,
        hub,
        style,
        rows: BTreeMap::new(),
        lagged: 0,
        csv: None,
        closing: Vec::new(),
        outbox: VecDeque::new(),
        stats: WatchStats::default(),
        restarts: Restarts::default(),
    };
    let mut closing: FuturesUnordered<Closing> = FuturesUnordered::new();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            () = sink.cancelled() => break,
            command = commands.recv() => match command {
                Some(Command::Watch(command)) => state.command(command),
                Some(_) => {}
                None => break,
            },
            Some(()) = closing.next(), if !closing.is_empty() => {}
            _ = tick.tick() => state.tick(rate, false),
        }
        for log in state.closing.drain(..) {
            closing.push(Box::pin(log.close()));
        }
        state.send_outbox();
    }
    // The CSV gets what arrived since the last tick.
    state.tick(rate, true);
    state.rows.clear();
    state.hub.shutdown(CANCEL_WAIT).await;
    if let Some(log) = state.csv.take() {
        log.close().await;
    }
    for log in state.closing.drain(..) {
        log.close().await;
    }
    while closing.next().await.is_some() {}
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
