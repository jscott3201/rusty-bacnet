//! What a watch hub makes of a request its device leaves unanswered
//! (#3188): a silent device ([`device`]), a silent object ([`object`]), or a
//! request too large for the device ([`size`]). On paused time, with each
//! of [`REQUESTS`].

use std::time::Duration;

use bacnet_client::client::outcome::{Origin, Outcome, RequestRecord, Service};
use bacnet_client::client::{ClientOptions, outcome};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::request_settings::RequestSettings;
use tokio::time::Instant;

use super::Why;
use super::hub::{Lease, Phase, Reads, WatchOptions};
use super::origin_tests::Records;
use super::test_lab::{Lab, RP, RPM, ai, object};

mod device;
mod object;
mod size;

/// The APDU timeouts, in seconds, and the retries each claim is tested
/// with: the lab's, a short pair without retries, and the client's
/// defaults.
const REQUESTS: [(u64, u8); 3] = [(1, 0), (3, 0), (6, 3)];

/// Those without the lab's, for the claims that take an hour or more.
const LONG: [(u64, u8); 2] = [REQUESTS[1], REQUESTS[2]];

/// The poll interval of these tests, the default.
const EVERY: Duration = Duration::from_secs(10);

/// How late the scheduler may look at what is due.
const TICK: Duration = Duration::from_millis(250);

/// A lab whose device holds AI 1 to the number asked for, and what its
/// client's requests do.
struct Case {
    lab: Lab,
    records: Records,
    /// One APDU timeout.
    one: Duration,
    /// A request and its retries, each a timeout.
    budget: Duration,
}

/// Points polled only.
fn polling() -> WatchOptions {
    WatchOptions {
        subscribe: false,
        ..WatchOptions::default()
    }
}

/// Points polled only, for two properties each, so 16 of them fill a
/// request.
fn values() -> WatchOptions {
    WatchOptions {
        reads: Reads::value(),
        ..polling()
    }
}

impl Case {
    async fn start(inputs: u32, options: WatchOptions, (timeout, retries): (u64, u8)) -> Self {
        let one = Duration::from_secs(timeout);
        let requests = RequestSettings::new()
            .with_apdu_timeout(one)
            .with_apdu_retries(retries);
        let (sink, records) = outcome::channel(50_000);
        let client = ClientOptions::default().with_request_records(std::sync::Arc::new(sink));
        Self {
            lab: Lab::start_holding(inputs, options, client, requests).await,
            records,
            one,
            budget: one * (u32::from(retries) + 1),
        }
    }

    /// Leases on AI 1 to `inputs`, in order.
    fn watch(&self, inputs: u32) -> Vec<Lease> {
        let points = (1..=inputs).map(|n| (object(ai(n)), super::PointOptions::default()));
        self.lab.hub.watch_all(points.collect()).unwrap()
    }

    /// The reads' records since the last look: service, origin, retries and
    /// whether it timed out.
    fn reads(&mut self) -> Vec<Read> {
        let records = std::iter::from_fn(|| self.records.try_recv().ok());
        records.filter_map(|record| Read::of(&record)).collect()
    }

    /// The reads sent at or after `from`.
    fn sent(&self, from: Instant) -> usize {
        self.lab.sent(RPM, from) + self.lab.sent(RP, from)
    }

    /// When each poll at or after `from` went: a ReadPropertyMultiple a
    /// second or more after the last.
    fn polls(&self, from: Instant) -> Vec<Instant> {
        let mut polls: Vec<Instant> = Vec::new();
        let mut last = None;
        for at in self.lab.sent_at(RPM).into_iter().filter(|at| *at >= from) {
            if last.is_none_or(|last| at > last + Duration::from_secs(1)) {
                polls.push(at);
            }
            last = Some(at);
        }
        polls
    }
}

/// A read as its record has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Read {
    service: u8,
    origin: Origin,
    retries: u8,
    timed_out: bool,
}

impl Read {
    fn of(record: &RequestRecord) -> Option<Self> {
        let service = match record.service {
            Service::Confirmed(ConfirmedServiceChoice::READ_PROPERTY) => RP,
            Service::Confirmed(ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE) => RPM,
            _ => return None,
        };
        Some(Self {
            service,
            origin: record.origin,
            retries: record.retries,
            timed_out: record.outcome == Outcome::Timeout,
        })
    }
}

/// Wait until `done`, looking every quarter second; past `within`, fail.
async fn wait(within: Duration, what: &str, done: impl Fn() -> bool) -> Duration {
    let from = Instant::now();
    while !done() {
        assert!(from.elapsed() <= within, "not within {within:?}: {what}");
        tokio::time::sleep(TICK).await;
    }
    from.elapsed()
}

/// Watch `leases` for `run`, looking every half second, which is less than
/// any wait too many takes: each is live all the while. The oldest any of
/// their values got.
async fn live(leases: &[&Lease], run: Duration) -> Duration {
    let until = Instant::now() + run;
    let mut oldest = Duration::ZERO;
    while Instant::now() < until {
        for lease in leases {
            let snapshot = lease.snapshot();
            assert_eq!(snapshot.state, Phase::Live, "{snapshot:?}");
            let read = snapshot.updated.expect("read once");
            oldest = oldest.max(read.elapsed());
        }
        tokio::time::sleep(2 * TICK).await;
    }
    oldest
}

/// Whether `lease`'s point is unreachable, the device being there.
fn unanswered(lease: &Lease) -> bool {
    let snapshot = lease.snapshot();
    (snapshot.state, snapshot.why) == (Phase::Unreachable, Some(Why::Unanswered))
}

fn is_live(lease: &Lease) -> bool {
    lease.snapshot().state == Phase::Live
}

fn is_unreachable(lease: &Lease) -> bool {
    lease.snapshot().state == Phase::Unreachable
}
