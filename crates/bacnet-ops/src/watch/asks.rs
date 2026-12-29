//! The hub's extra asks (#3188): the requests its scheduler sends beside a
//! device's polls and starts, to tell a silent device from a silent object
//! or a request too large for it.
//!
//! Each has as many attempts as the device needs ([`Tries`]) unless the
//! scheduler says how many, one for nearly every device, so it waits one
//! APDU timeout at most from when it goes out. It is charged to the hub and
//! recorded as [`Origin::WatchPoll`], whatever job it belongs to.
//! [`isolate`] says how a device's answers and silences are read.
//!
//! [`Tries`]: crate::client::tries::Tries

use std::sync::Arc;

use bacnet_client::client::outcome::Origin;
use bacnet_client::host::with_origin;
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use tokio::time::Instant;

use super::hub::Inner;
use super::hub::first::state_texts;
use super::jobs::{First, IDENTITY_ROW};
use super::shared::Shared;
use super::support::NameAnswer;
use crate::client::batch::isolate::{self, Ask, Found, ProbeEnd, Probed, Probes, Reply, Way};
use crate::client::batch::proof::{Proved, Told, Unproven};
use crate::client::batch::{BatchRow, Cut};
use crate::client::tries::{Attempts, Tries};
use crate::client::{RpmFailure, failed_locally, rpm_failure, unreachable};
use crate::device::DeviceAddress;
use crate::device::confirm::{named, unnamed};
use crate::format::RawRow;

/// What came of points asked alone.
#[derive(Debug)]
pub(super) struct Alone {
    /// The asks sent, in order, each with its point; one left unanswered is
    /// the last.
    pub(super) replies: Vec<(u32, Reply)>,
    /// What the probes after it found; `None` when none was needed.
    pub(super) probed: Option<Probed<u32>>,
}

/// What came of the one property asked for by ReadPropertyMultiple, to tell
/// whether the device answers that at all.
#[derive(Debug)]
pub(super) struct Served {
    /// The point it is of.
    pub(super) process: u32,
    /// When the request was over.
    pub(super) at: Instant,
    /// The device answered, with a value or an error, and with the way's
    /// proof if it has one.
    pub(super) answered: bool,
    /// A device answered, but not with that.
    pub(super) unproven: Option<Unproven>,
    /// What the probes found, if nothing came back, or not the proof after
    /// an error.
    pub(super) probed: Option<Probed<u32>>,
}

/// Why a device is silent whose last request was that one.
pub(super) const UNSERVED: &str = "the device isn't answering";

/// Whether the device at `address` is there, as `probes` tell.
pub(super) async fn probe<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    probes: Probes<u32>,
) -> Probed<u32> {
    there(&inner, &address, &[], &probes).await
}

/// The same after a request for the points of `asked` went unanswered.
pub(super) async fn there<T: TransportPort + 'static>(
    inner: &Inner<T>,
    address: &DeviceAddress,
    asked: &[u32],
    probes: &Probes<u32>,
) -> Probed<u32> {
    let client = &inner.client;
    let probe = async {
        match Way::to(client.low_level(), client.limits(), address, &probes.tries).await {
            Ok(way) => way.probe(probes, |key| asked.contains(key)).await,
            Err(error) => Probed {
                missed: Vec::new(),
                lost: 0,
                end: ProbeEnd::Failed(error),
            },
        }
    };
    with_origin(Origin::WatchPoll, probe).await
}

/// What is found of the point of `process`, whose first read alone just went
/// unanswered, when it is asked again later: only whether the device is
/// there.
pub(super) async fn once<T: TransportPort + 'static>(
    inner: &Inner<T>,
    address: &DeviceAddress,
    process: u32,
    probes: &Probes<u32>,
) -> Found<u32> {
    let given_up = Instant::now();
    Found {
        probed: vec![there(inner, address, &[process], probes).await],
        asked: (vec![process], given_up),
        rode: false,
        silent: Vec::new(),
        mute: Vec::new(),
        unasked: vec![process],
        missed: None,
        served: 0,
    }
}

/// Send `ask` to the device at `address` by ReadPropertyMultiple, with
/// `attempts`. Left unanswered it is followed by `probes`, from the point
/// that answered last, be it the same: that shows the service to be why.
pub(super) async fn service<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    (ask, attempts): (Ask<u32>, Attempts),
    probes: Probes<u32>,
) -> Served {
    let client = &inner.client;
    let mut served = Served {
        process: ask.key,
        at: Instant::now(),
        answered: false,
        unproven: None,
        probed: None,
    };
    let row = BatchRow {
        key: ask.key,
        object: ask.object,
        wanted: vec![ask.property],
        one_by_one: 1,
        origin: None,
        cut: Cut::No,
    };
    let asked = async {
        let way = Way::to(client.low_level(), client.limits(), &address, &probes.tries).await;
        let Ok(way) = way else {
            return;
        };
        let read = way.batch(&[row], attempts).await;
        served.at = Instant::now();
        match read {
            Err(error) if unreachable(&error) => {
                served.probed = Some(way.probe(&probes, |_| false).await);
            }
            Err(error) if failed_locally(&error) => {}
            Err(error) => {
                served.answered = true;
                if rpm_failure(&error) == RpmFailure::Refused {
                    client.refuse_rpm(&address);
                }
            }
            Ok(Told::Rows(_)) => served.answered = true,
            Ok(Told::Unproven(unproven)) => served.unproven = Some(unproven),
            Ok(Told::ProofLost(_)) => {
                served.probed = Some(way.probe(&probes, |_| false).await);
            }
        }
    };
    with_origin(Origin::WatchPoll, asked).await;
    served
}

/// What an ask of a point alone follows: so what it says of the device that
/// nothing comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum After {
    /// Answers, for all that is known, or a request left unanswered.
    /// Nothing back is silence, and probed.
    Answers,
    /// The silence of this object, the device being there. Nothing back is
    /// no news.
    Known,
}

/// Send `asks` to the device at `address` one after another, each with
/// `attempts`, up to the first left unanswered. That one is followed by
/// `probes`, as the device may have gone since its last answer, unless it is
/// known to be the object's silence. `after` says what they follow.
pub(super) async fn alone<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    (asks, attempts, after): (Vec<Ask<u32>>, Attempts, After),
    probes: Probes<u32>,
) -> Alone {
    let client = &inner.client;
    let mut found = Alone {
        replies: Vec::with_capacity(asks.len()),
        probed: None,
    };
    let ask = async {
        let way = match Way::to(client.low_level(), client.limits(), &address, &probes.tries).await
        {
            Ok(way) => way,
            Err(error) => {
                let failed = |ask: &Ask<u32>| (ask.key, Reply::Failed(error));
                found.replies.extend(asks.first().map(failed));
                return;
            }
        };
        for ask in &asks {
            let reply = way.ask(ask, attempts).await;
            let go_on = matches!(reply, Reply::Answer(_));
            let silent = matches!(reply, Reply::Nothing(_));
            found.replies.push((ask.key, reply));
            if silent && after != After::Known {
                found.probed = Some(way.probe(&probes, |key| *key == ask.key).await);
            }
            if !go_on {
                return;
            }
        }
    };
    with_origin(Origin::WatchPoll, ask).await;
    found
}

/// Send the device at `address` one ReadPropertyMultiple for `rows` with
/// `attempts`: the test of a limit its silence taught. The values are
/// dropped. Whether the device answered with the way's proof: if not, the
/// answer says nothing of the limit.
///
/// # Errors
///
/// The request's failure, the device's silence included, be it only to the
/// proof after that.
pub(super) async fn large<T: TransportPort + 'static>(
    inner: Arc<Inner<T>>,
    address: DeviceAddress,
    (rows, attempts): (Vec<BatchRow<u32>>, Attempts),
    tries: Tries,
) -> Result<Proved, Error> {
    let client = &inner.client;
    let ask = async {
        let way = Way::to(client.low_level(), client.limits(), &address, &tries).await?;
        match way.batch(&rows, attempts).await? {
            Told::Rows(_) => Ok(Ok(())),
            Told::Unproven(unproven) => Ok(Err(unproven)),
            Told::ProofLost(error) => Err(error),
        }
    };
    with_origin(Origin::WatchPoll, ask).await
}

/// What a run of probes in `found` was answered to the question which
/// instance the device is, the last one, if one asked it. Nothing is marked
/// for it: that is the scheduler's.
pub(super) fn named_by(found: &Found<u32>) -> Option<NameAnswer> {
    let answered = found
        .probed
        .iter()
        .rev()
        .find_map(|probed| match &probed.end {
            ProbeEnd::Answered(IDENTITY_ROW, value) => Some(value.clone()),
            _ => None,
        });
    let rows = [(PropertyIdentifier::OBJECT_IDENTIFIER, answered?)];
    let named = named(&rows).ok_or_else(|| unnamed(&rows));
    Some(NameAnswer::from(&named))
}

/// What came of a point's first read once its request went unanswered.
pub(super) struct Rescued {
    /// Its rows, or why there are none: `error`, or the client's own
    /// failure since.
    pub(super) first: Result<Vec<RawRow>, Error>,
    pub(super) found: Found<u32>,
}

/// Go on after `shared`'s first read, as `first` has it, went unanswered
/// with `error`: a ReadPropertyMultiple when `whole`, and a ReadProperty
/// otherwise. `probes` tell whether the device is there; if so, the point
/// is asked alone, its state texts last when its settings want them.
pub(super) async fn rescue<T: TransportPort + 'static>(
    inner: &Inner<T>,
    (shared, address): (&Shared, &DeviceAddress),
    first: &First,
    (error, whole): (Error, bool),
    probes: &Probes<u32>,
) -> Result<Rescued, Error> {
    let client = &inner.client;
    let row = first.row(shared.process, shared.point.object);
    let rescue = async {
        let way = Way::to(client.low_level(), client.limits(), address, &probes.tries).await?;
        let mut alone = isolate::row(&way, &row, whole, probes).await;
        let found = alone.found.take().expect("an unanswered request was given");
        let read = alone.read.rows.pop().and_then(|(_, rows)| rows.ok());
        let Some(mut rows) = read else {
            let first = Err(alone.read.stopped.unwrap_or(error));
            return Ok(Rescued { first, found });
        };
        if inner.options.reads.state_texts {
            let mut reader = client.reader(address, None);
            // Two properties at most, but its last request for several
            // was left unanswered.
            reader.rpm &= !whole;
            let wanted = first.properties();
            let texts = state_texts(&mut reader, shared.point.object, &wanted);
            rows.extend(probes.tries.within(way.needed(), texts).await);
        }
        Ok(Rescued {
            first: Ok(rows),
            found,
        })
    };
    with_origin(Origin::WatchPoll, rescue).await
}
